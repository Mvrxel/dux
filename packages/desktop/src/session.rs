use crate::Result;
use dux_client::{
    Client,
    workspace::{Selection, Text, Update, Workspace},
};
use dux_protocol::{
    Account, Approvals, Attention, Control, Decision, Entry, Listing, Model, Prompt, RunId,
    Scheduled, SpaceSnapshot, Start, Steer, Task, TaskControl, Topic,
};
use rune::Waker;
use std::{
    path::PathBuf,
    sync::mpsc::{self, Receiver, SyncSender},
    thread,
};
use uuid::Uuid;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Message {
    pub space: i64,
    pub target: Option<RunId>,
    pub model: Option<String>,
    pub reply_to: Option<Uuid>,
    pub attention: Option<Attention>,
    pub text: String,
}

pub enum Command {
    Send(Message, Uuid),
    Login,
    /// Opens a project, or adds a named space to it.
    Project(PathBuf, Option<String>),
    Create(String),
    Unlink(i64, i64),
    Folder(i64, Option<PathBuf>),
    Approvals(Approvals),
    Task(i64, i64, i64, TaskAction),
    Steer(i64, RunId, String),
    Model(String),
    Decide(RunId, Decision),
    Cancel(i64, RunId, Control),
    Resume(i64, RunId, Control),
    Browse(i64, Option<RunId>),
}

#[derive(Clone, Copy, PartialEq)]
pub enum TaskAction {
    Stop,
    Resume,
}

impl Command {
    /// The subscription answers these with the page of the space they open.
    pub fn navigates(&self) -> bool {
        matches!(self, Self::Browse(..) | Self::Project(..) | Self::Create(_))
    }

    fn perform(
        self,
        client: &Client,
        select: &SyncSender<Selection>,
        personal: bool,
    ) -> Result<()> {
        match self {
            Self::Send(message, request_id) => {
                let Message {
                    space,
                    target,
                    model,
                    reply_to,
                    attention,
                    text,
                } = message;
                if personal {
                    client.turn(
                        space,
                        &dux_protocol::Turn {
                            request_id,
                            text,
                            reply_to,
                            attention,
                        },
                    )?;
                } else if let Some(id) = target {
                    client.steer(space, id, Steer { request_id, text })?;
                } else if let Some(model) = model {
                    client.chat(space).send(&Prompt {
                        request_id,
                        reply_to,
                        attention,
                        delivery: None,
                        model,
                        text,
                        skills: vec![],
                    })?;
                } else {
                    client.start_in(
                        space,
                        Start {
                            request_id,
                            task: text,
                            workflow: "reviewed".into(),
                        },
                    )?;
                }
            }
            Self::Login => return Err("Use the sign-in worker".into()),
            Self::Unlink(space, project_id) => {
                client.link_project(
                    space,
                    dux_protocol::approval::ProjectLink {
                        project_id,
                        attached: false,
                        request_id: Uuid::new_v4(),
                    },
                )?;
            }
            Self::Folder(space, folder) => {
                client.set_folder(space, folder.as_deref())?;
            }
            Self::Approvals(mode) => client.set_approvals(mode)?,
            Self::Task(space, id, revision, action) => {
                let control = TaskControl {
                    request_id: Uuid::new_v4(),
                    expected_revision: revision,
                    text: None,
                };
                let tasks = client.tasks(space);
                match action {
                    TaskAction::Stop => tasks.cancel(id, &control)?,
                    TaskAction::Resume => tasks.resume(id, &control)?,
                };
            }
            Self::Steer(space, id, text) => {
                client.steer(space, id, Steer::new(text))?;
            }
            Self::Project(folder, name) => {
                let space = client.add_project(&folder, name.as_deref())?.id;
                select.try_send(Selection { space, focus: None })?;
            }
            Self::Create(name) => {
                let space = client.create_space(&name)?.id;
                select.try_send(Selection { space, focus: None })?;
            }
            Self::Model(model) => client.select_model(&model)?,
            Self::Decide(id, decision) => {
                if personal {
                    client.answer_conversation(id, decision)?;
                } else {
                    client.answer(id, decision)?;
                }
            }
            Self::Cancel(space, id, control) => {
                client.chat(space).cancel(id, &control)?;
            }
            Self::Resume(space, id, control) => {
                client.chat(space).resume(id, &control)?;
            }
            Self::Browse(space, focus) => select.try_send(Selection { space, focus })?,
        }
        Ok(())
    }
}

pub enum Event {
    ProjectChanged(Result<()>),
    SignIn(Result<()>),
    Live(SpaceSnapshot),
    Text(Vec<Text>),
    Offline,
    Revoked,
    Models(Result<Vec<Model>>),
    Folders(String, Result<Listing>),
    Inspected(Query, Result<Inspection>),
    Done(Result<Option<SpaceSnapshot>>),
}

#[derive(Clone, Copy, PartialEq)]
pub enum Query {
    Details,
    Run { id: RunId, revision: Option<i64> },
    Task { id: i64, revision: i64 },
}

pub enum Inspection {
    Run(Entry),
    Details {
        mode: Option<Approvals>,
        approvals: Vec<dux_protocol::approval::Approval>,
        projects: Vec<dux_protocol::Space>,
        topics: Vec<Topic>,
        routines: Vec<Scheduled>,
    },
    Task(Box<Task>),
}

impl Query {
    fn load(self, client: &Client, space: i64, personal: bool) -> Result<Inspection> {
        let tasks = client.tasks(space);
        Ok(match self {
            Self::Run { id, .. } => Inspection::Run(client.entry(space, id)?),
            Self::Details => Inspection::Details {
                mode: if personal {
                    Some(client.profile()?.approvals)
                } else {
                    None
                },
                approvals: if personal {
                    client.pending_approvals(space)?
                } else {
                    Vec::new()
                },
                projects: if personal {
                    client.projects(space)?
                } else {
                    Vec::new()
                },
                topics: tasks.topics()?,
                routines: if personal {
                    Vec::new()
                } else {
                    client.code(space).schedules()?
                },
            },
            Self::Task { id, .. } => Inspection::Task(Box::new(tasks.get(id)?)),
        })
    }
}

pub struct Session {
    pub commands: SyncSender<Command>,
    pub models: SyncSender<()>,
    pub inspect: SyncSender<(i64, Query)>,
    pub folders: SyncSender<String>,
    pub events: Receiver<Event>,
}

pub fn selection(page: &SpaceSnapshot) -> (i64, Option<RunId>) {
    (page.space.id, page.focus)
}

impl Session {
    pub fn start(home: PathBuf, stream: Workspace, wake: Waker, personal: bool) -> Self {
        let (commands, queue) = mpsc::sync_channel::<Command>(1);
        let (models, requests) = mpsc::sync_channel(1);
        let (inspect, reads) = mpsc::sync_channel::<(i64, Query)>(1);
        let (folders, paths) = mpsc::sync_channel::<String>(1);
        let (send, events) = mpsc::sync_channel(4);
        let (select, changes) = mpsc::sync_channel(1);
        let emit = move |event| -> Result<()> {
            send.send(event)?;
            wake();
            Ok(())
        };
        let listen = emit.clone();
        let target = stream.target();
        let profile = home;

        thread::spawn(move || {
            stream.follow(&profile, changes, |update| {
                listen(match update {
                    Update::Page(page) => Event::Live(page),
                    Update::Text(text) => Event::Text(text),
                    Update::Offline => Event::Offline,
                    Update::Revoked => Event::Revoked,
                    Update::Selected(result) => Event::Done(result.map(Some)),
                })
            });
        });
        let panel = emit.clone();
        let profile = target.clone();
        thread::spawn(move || {
            for (space, query) in reads {
                let result = profile
                    .client()
                    .and_then(|c| query.load(&c, space, personal));
                if panel(Event::Inspected(query, result)).is_err() {
                    break;
                }
            }
        });
        let browse = emit.clone();
        let profile = target.clone();
        thread::spawn(move || {
            for path in paths {
                let result = profile.client().and_then(|c| c.folders(&path));
                if browse(Event::Folders(path, result)).is_err() {
                    break;
                }
            }
        });
        // A provider lookup can take 35 seconds. Keep the command queue available.
        let catalog = emit.clone();
        let profile = target.clone();
        thread::spawn(move || {
            for () in requests {
                if catalog(Event::Models(load_models(&profile))).is_err() {
                    break;
                }
            }
        });
        thread::spawn(move || {
            for command in queue {
                if matches!(command, Command::Login) {
                    let profile = target.clone();
                    let publish = emit.clone();
                    thread::spawn(move || {
                        let outcome = Event::SignIn(login(&profile));
                        if publish(outcome).is_err() {
                            eprintln!("Sign-in window closed");
                        }
                    });
                    if emit(Event::Done(Ok(None))).is_err() {
                        break;
                    }
                    continue;
                }
                let project = matches!(
                    command,
                    Command::Unlink(..) | Command::Folder(..) | Command::Approvals(_)
                );
                let browsing = command.navigates();
                let result = target
                    .client()
                    .and_then(|client| command.perform(&client, &select, personal));
                // The subscription completes navigation after installing the new page.
                if browsing && result.is_ok() {
                    continue;
                }
                let event = if project {
                    Event::ProjectChanged(result)
                } else {
                    Event::Done(result.map(|()| None))
                };
                if emit(event).is_err() {
                    break;
                }
            }
        });
        Self {
            commands,
            models,
            inspect,
            folders,
            events,
        }
    }
}

fn load_models(target: &dux_client::connection::Target) -> Result<Vec<Model>> {
    let client = target.client()?;
    if client.account()? == Account::SignedOut {
        return Err("Run dux login to add ChatGPT models.".into());
    }
    client.models()
}

fn login(target: &dux_client::connection::Target) -> Result<()> {
    let client = target.client()?;
    let login = client.login()?;
    dux_client::chatgpt::open_browser(&login)?;
    loop {
        thread::sleep(std::time::Duration::from_secs(1));
        if let Some(account) = client.login_result(login.id)? {
            if matches!(
                account,
                Account::Connected {
                    plan_enabled: true,
                    ..
                }
            ) {
                return Ok(());
            }
            return Err("Enable ChatGPT plan access to send messages.".into());
        }
    }
}
