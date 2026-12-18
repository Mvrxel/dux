use crate::Result;
use dux_client::Client;
use dux_protocol::{Account, Control, Decision, Model, Prompt, RunId, SpaceSnapshot, Start, Steer};
use rune::Waker;
use std::{
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, SyncSender},
    thread,
    time::Duration,
};
use uuid::Uuid;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Message {
    pub space: i64,
    pub target: Option<RunId>,
    pub model: Option<String>,
    pub text: String,
}

pub enum Command {
    Send(Message, Uuid),
    Decide(RunId, Decision),
    Cancel(i64, RunId, Control),
    Resume(i64, RunId, Control),
    Browse(i64, Option<RunId>),
}

impl Command {
    fn perform(self, client: &Client) -> Result<Option<SpaceSnapshot>> {
        match self {
            Self::Send(message, request_id) => {
                let Message {
                    space,
                    target,
                    model,
                    text,
                } = message;
                if let Some(id) = target {
                    client.steer(space, id, Steer { request_id, text })?;
                } else if let Some(model) = model {
                    client.chat(space).send(&Prompt {
                        request_id,
                        reply_to: None,
                        attention: None,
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
            Self::Decide(id, decision) => {
                client.answer(id, decision)?;
            }
            Self::Cancel(space, id, control) => {
                client.chat(space).cancel(id, &control)?;
            }
            Self::Resume(space, id, control) => {
                client.chat(space).resume(id, &control)?;
            }
            Self::Browse(space, focus) => return Ok(Some(client.space(space, focus)?)),
        }
        Ok(None)
    }
}

pub enum Event {
    Live(SpaceSnapshot),
    Offline,
    Models(Result<Vec<Model>>),
    Done(Result<Option<SpaceSnapshot>>),
}

pub struct Session {
    pub commands: SyncSender<Command>,
    pub models: SyncSender<()>,
    pub events: Receiver<Event>,
}

type Selection = (i64, Option<RunId>);

pub fn selection(page: &SpaceSnapshot) -> Selection {
    (page.space.id, page.focus)
}

impl Session {
    pub fn start(home: PathBuf, initial: Selection, wake: Waker) -> Self {
        let (commands, queue) = mpsc::sync_channel::<Command>(1);
        let (models, requests) = mpsc::sync_channel(1);
        let (send, events) = mpsc::sync_channel(4);
        let (select, changes) = mpsc::sync_channel(1);
        let emit = move |event| -> Result<()> {
            send.send(event)?;
            wake();
            Ok(())
        };
        let listen = emit.clone();
        let profile = home.clone();
        thread::spawn(move || follow(&profile, initial, changes, listen));
        // A provider lookup can take 35 seconds. Keep the command queue available.
        let catalog = emit.clone();
        let profile = home.clone();
        thread::spawn(move || {
            for () in requests {
                if catalog(Event::Models(load_models(&profile))).is_err() {
                    break;
                }
            }
        });
        thread::spawn(move || {
            for command in queue {
                let result = Client::discover(&home).and_then(|client| command.perform(&client));
                let next = result.as_ref().ok().and_then(Option::as_ref).map(selection);
                if emit(Event::Done(result)).is_err() {
                    break;
                }
                if let Some(next) = next
                    && select.send(next).is_err()
                {
                    break;
                }
            }
        });
        Self {
            commands,
            models,
            events,
        }
    }
}

fn load_models(home: &Path) -> Result<Vec<Model>> {
    let client = Client::discover(home)?;
    if client.account()? == Account::SignedOut {
        return Err("Run dux login to add ChatGPT models.".into());
    }
    client.models()
}

fn follow(
    home: &Path,
    mut view: Selection,
    changes: Receiver<Selection>,
    emit: impl Fn(Event) -> Result<()>,
) {
    loop {
        let mut next = None;
        let result = Client::discover(home).and_then(|client| {
            client.follow_space(
                view.0,
                view.1,
                |page| emit(Event::Live(page)),
                || {
                    next = changes.try_recv().ok();
                    next.is_some()
                },
            )
        });
        if let Some(selected) = next {
            view = selected;
        } else if result.is_err() {
            if emit(Event::Offline).is_err() {
                return;
            }
            match changes.recv_timeout(Duration::from_secs(1)) {
                Ok(selected) => view = selected,
                Err(mpsc::RecvTimeoutError::Disconnected) => return,
                Err(mpsc::RecvTimeoutError::Timeout) => (),
            }
        }
    }
}
