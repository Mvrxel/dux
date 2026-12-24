mod appearance;
mod connection;
mod folders;
mod guide;
mod picker;
mod preview;
mod session;
mod threads;
mod ui;

use dux_client::Client;
use dux_protocol::{Attention, RunId, SpaceSnapshot};
use guide::{Guide, Progress};
use picker::{Catalog, Menu};
use rune::{AppSpec, ColorScheme, Key, KeyEvent, TextEdit, Tx, Waker};
use session::{Command, Event, Inspection, Message, Query, Session, selection};
use std::{env, path::PathBuf};
use uuid::Uuid;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

#[derive(Clone, Copy, PartialEq)]
enum Work {
    Preview,
    PullRequest,
    Connection,
    Details,
    Tasks,
    Automations,
    Files,
    NeedsYou,
    Activity(RunId),
    Task(i64),
}

enum Reply {
    Steer(RunId),
    Quote(Uuid, String),
}

struct State {
    connection: connection::Connection,
    personal: bool,
    /// No ChatGPT account can answer. Conversations stay readable.
    signed_out: bool,
    guide: Option<Guide>,
    progress: Progress,
    spaces_open: bool,
    sidebar_hidden: bool,
    panel_expanded: bool,
    /// Projects folded in the sidebar, by folder.
    collapsed: std::collections::BTreeSet<String>,
    adding: Option<folders::Adding>,
    robot: ui::RobotDraft,
    new_name: TextEdit,
    browser: Option<folders::Browser>,
    space_filter: TextEdit,
    drafts: std::collections::BTreeMap<i64, TextEdit>,
    page: SpaceSnapshot,
    scheme: ColorScheme,
    theme_error: Option<String>,
    show_activity: bool,
    show_done: bool,
    show_files: bool,
    files: ui::files::Viewer,
    /// The user closed the panel that a wide window opens by itself.
    panel_closed: bool,
    hint: TextEdit,
    home: PathBuf,
    stream: Option<dux_client::workspace::Workspace>,
    session: Option<Session>,
    input: TextEdit,
    menu: Option<Menu>,
    catalog: Catalog,
    search: TextEdit,
    work: Option<Work>,
    preview: preview::Preview,
    pull_revision: u64,
    pull_description: bool,
    check_filter: Option<dux_protocol::pull_request::Status>,
    /// The panel to show once this Space has loaded.
    opening: Option<(i64, Work)>,
    requested: Option<Query>,
    inspection: Option<Result<Inspection>>,
    expanded_handoff: Option<RunId>,
    reply: Option<Reply>,
    /// A message whose thread fills the conversation, without everything said in between.
    thread: Option<Uuid>,
    /// Quoted message and the reply to return to, both in the current timeline.
    quote_jump: Option<(Uuid, Uuid)>,
    attention: Option<Attention>,
    model: Option<String>,
    pending: bool,
    sending: bool,
    retry: Option<(Message, Uuid)>,
    offline: bool,
    error: Option<String>,
    focus_input: bool,
}

impl State {
    fn new(home: PathBuf, page: SpaceSnapshot) -> Self {
        Self {
            connection: connection::Connection::default(),
            home,
            personal: false,
            signed_out: false,
            guide: None,
            progress: Progress::default(),
            spaces_open: false,
            sidebar_hidden: false,
            panel_expanded: false,
            collapsed: Default::default(),
            adding: None,
            robot: Default::default(),
            new_name: TextEdit::default(),
            browser: None,
            space_filter: TextEdit::default(),
            drafts: Default::default(),
            scheme: ColorScheme::System,
            theme_error: None,
            show_activity: false,
            show_done: false,
            show_files: false,
            files: Default::default(),
            panel_closed: false,
            hint: TextEdit::default(),
            page,
            stream: None,
            session: None,
            input: TextEdit::default(),
            menu: None,
            catalog: Catalog::Idle,
            search: TextEdit::default(),
            work: None,
            preview: preview::Preview::default(),
            pull_revision: 0,
            pull_description: false,
            check_filter: None,
            opening: None,
            requested: None,
            inspection: None,
            expanded_handoff: None,
            reply: None,
            thread: None,
            quote_jump: None,
            attention: None,
            model: None,
            pending: false,
            sending: false,
            retry: None,
            offline: false,
            error: None,
            focus_input: true,
        }
    }

    fn setup(&mut self, wake: Waker) {
        self.connection.wake = Some(wake.clone());
        if let Some(name) = self.connection.startup.take() {
            self.change_connection(false, Some(name));
        }
        if let Some(stream) = self.stream.take() {
            self.session = Some(Session::start(
                self.home.clone(),
                stream,
                wake,
                self.personal,
            ));
        }
    }

    fn poll(&mut self, _: f64, tx: &mut Tx) -> bool {
        let mut changed = self.poll_connection();
        changed |= self.preview.poll();
        while let Some(event) = self.session.as_ref().and_then(|s| s.events.try_recv().ok()) {
            self.receive(event, tx);
            changed = true;
        }
        if self.work == Some(Work::Files) && self.files.due.is_some_and(|due| tx.clock() >= due) {
            self.files.reload();
        }
        self.inspect_panel();
        self.load_folders();
        self.load_repositories();
        if std::mem::take(&mut self.focus_input) {
            tx.focus("composer", false);
            changed = true;
        }
        changed
    }

    fn inspect_panel(&mut self) {
        let query = match self.work {
            Some(Work::PullRequest) => Some(Query::PullRequest {
                space: self.page.space.id,
                revision: self.pull_revision,
            }),
            Some(Work::Files) if !self.personal || self.page.folder.is_some() => {
                Some(Query::Files {
                    space: self.page.space.id,
                    refresh: self.files.refresh,
                })
            }
            Some(Work::Details) => Some(Query::Details),
            // Any change of the work may have finished or started something that repeats.
            Some(Work::Automations) => Some(Query::Automations {
                revision: self.page.tasks.iter().map(|t| t.revision).sum(),
            }),
            Some(Work::Activity(id)) => Some(Query::Run {
                id,
                revision: self.revision(id),
            }),
            Some(Work::Task(id)) => {
                self.page
                    .tasks
                    .iter()
                    .find(|t| t.id == id)
                    .map(|task| Query::Task {
                        id,
                        revision: task.revision,
                    })
            }
            _ => None,
        };
        if self.requested == query {
            return;
        }
        // A helper reports often. Keep its last view on screen while the next one loads.
        let same = matches!((&query, &self.inspection),
            (Some(Query::Run { id, .. }), Some(Ok(Inspection::Run(entry)))) if entry.run.id == *id)
            || matches!(
                (&query, &self.inspection),
                (
                    Some(Query::Automations { .. }),
                    Some(Ok(Inspection::Automations(_)))
                )
            )
            || matches!(
                (&query, &self.inspection),
                (Some(Query::Files { .. }), Some(Ok(Inspection::Files(_))))
            );
        if !same {
            self.inspection = None;
        }
        self.requested = None;
        if let Some(query) = query
            && let Some(session) = &self.session
        {
            match session.inspect.try_send((self.page.space.id, query)) {
                Ok(()) => self.requested = Some(query),
                Err(std::sync::mpsc::TrySendError::Full(_)) => (),
                Err(std::sync::mpsc::TrySendError::Disconnected(_)) => {
                    self.requested = Some(query);
                    self.inspection = Some(Err("Reopen dux to load details.".into()));
                }
            }
        }
    }

    /// Changes when the run does something, so an open view knows to reload.
    fn revision(&self, id: RunId) -> Option<i64> {
        let tasks = self.page.tasks.iter();
        let helper = tasks.flat_map(|t| t.helpers.iter().chain(&t.lead));
        helper
            .filter(|h| h.run_id == id)
            .find_map(|h| h.revision)
            .or_else(|| {
                let entry = self.page.entries.iter().find(|e| e.run.id == id)?;
                entry.activity.last().map(|a| a.id)
            })
    }

    fn send_hint(&mut self, id: RunId) {
        let text = self.hint.text.trim().to_owned();
        if !text.is_empty() && !self.pending {
            self.hint.clear();
            self.post(Command::Steer(self.page.space.id, id, text));
        }
    }

    /// Shows one thread alone. A draft stays, and sending it continues the thread.
    fn show_thread(&mut self, id: Uuid, tx: &mut Tx) {
        self.thread = Some(id);
        self.quote_jump = None;
        self.reply = None;
        tx.scroll_to_bottom("messages");
        tx.focus("composer", false);
    }

    fn return_to_reply(&mut self, tx: &mut Tx) {
        if let Some((_, reply)) = self.quote_jump.take() {
            tx.scroll_center(format!("exchange-{reply}"));
        }
    }

    fn open_thread(&self) -> Option<Vec<&dux_protocol::ChatPart>> {
        threads::thread(&self.page.messages, self.thread?)
    }

    fn steering(&self) -> bool {
        matches!(self.reply, Some(Reply::Steer(_)))
    }

    /// The newest chat answer still in progress on this page, and the attempt producing it.
    /// While an earlier task is in focus, only that task counts: Stop must never reach a
    /// run the user is not looking at.
    fn answering(&self) -> Option<(RunId, Uuid)> {
        use dux_protocol::Status::{Generating, Queued};
        self.page
            .entries
            .iter()
            .rev()
            .map(|entry| &entry.run)
            .filter(|run| matches!(run.status, Generating | Queued))
            .filter(|run| self.page.focus.is_none_or(|focus| focus == run.id))
            .find_map(|run| run.chat.as_ref().map(|chat| (run.id, chat.attempt_id)))
    }

    fn begin_draft(&mut self) {
        let text = self.input.text.trim_start();
        let empty = text.is_empty() || picker::is_command(text);
        dux_client::chat::DraftFocus::VisibleRuns.update(
            &mut self.attention,
            Some(&self.page),
            empty,
        );
    }

    fn receive(&mut self, event: Event, tx: &mut Tx) {
        match event {
            Event::Live(page) => {
                if selection(&page) == selection(&self.page) {
                    if self.work == Some(Work::Files) && self.page.folder != page.folder {
                        self.files.reset();
                        self.inspection = None;
                        self.requested = None;
                    }
                    self.offline = false;
                    if self.page.folder != page.folder {
                        self.refresh_pull();
                    }
                    self.page = page;
                }
            }
            Event::Text(updates) => {
                for update in updates {
                    update.apply(&mut self.page);
                }
            }
            Event::ProjectChanged(result) => {
                self.pending = false;
                match result {
                    Ok(()) => {
                        self.requested = None;
                        self.browser = None;
                    }
                    Err(error) => self.error = Some(error.to_string()),
                }
            }
            Event::Link(attempt, link) => self.received_link(attempt, link),
            Event::SignIn(attempt, result) => self.signed_in(attempt, result),
            Event::Repositories(result) => self.suggest(result),
            Event::Offline => self.offline = true,
            Event::Revoked => {
                self.offline = true;
                self.pending = false;
                self.connection.revoked = true;
                self.session = None;
                self.open_work(Work::Connection);
            }
            Event::Inspected(query, result) => {
                if self.requested == Some(query) {
                    if matches!(result, Ok(Inspection::Files(_))) {
                        let due = tx.clock() + 5.0;
                        self.files.due = Some(due);
                        tx.wake_at(due);
                    }
                    self.inspection = Some(result);
                }
            }
            Event::Folders(path, result) => {
                if let Some(browser) = &mut self.browser {
                    browser.receive(path, result);
                }
            }
            Event::Models(result) => {
                self.catalog = match result {
                    Ok(models) => Catalog::Ready(models),
                    Err(error) => Catalog::Unavailable(error.to_string()),
                };
            }
            Event::Done(result) => {
                self.pending = false;
                let sending = std::mem::take(&mut self.sending);
                match result {
                    Err(error) if error.is::<dux_client::SignInRequired>() => {
                        self.opening = None;
                        self.signed_out = true;
                    }
                    Err(error) => {
                        self.opening = None;
                        self.error = Some(error.to_string());
                    }
                    Ok(Some(page)) => {
                        if self.page.space.id != page.space.id {
                            self.preview = preview::Preview::default();
                            self.drafts
                                .insert(self.page.space.id, std::mem::take(&mut self.input));
                            self.input = self.drafts.remove(&page.space.id).unwrap_or_default();
                            self.retry = None;
                            self.attention = None;
                            self.requested = None;
                            self.inspection = None;
                            self.space_filter.clear();
                        }
                        self.spaces_open = false;
                        self.robot = Default::default();
                        self.adding = None;
                        self.browser = None;
                        self.page = page;
                        self.offline = false;
                        self.reply = None;
                        self.thread = None;
                        self.quote_jump = None;
                        let closed = self.panel_closed;
                        self.close_work();
                        self.panel_closed = closed;
                        self.menu = None;
                        if self.guide.is_some() {
                            self.finish_guide();
                        }
                        if let Some((space, work)) = self.opening.take()
                            && space == self.page.space.id
                        {
                            self.open_work(work);
                        }
                        tx.scroll_to_bottom("messages");
                    }
                    Ok(None) if sending => {
                        self.signed_out = false;
                        if self.personal
                            && self.retry.as_ref().is_some_and(|(message, _)| {
                                let text = self.input.text.trim();
                                text.strip_prefix('/').unwrap_or(text) != message.text
                            })
                        {
                            self.retry = None;
                            return;
                        }
                        self.retry = None;
                        self.input.clear();
                        self.quote_jump = None;
                        let quoted = matches!(self.reply.take(), Some(Reply::Quote(..)));
                        self.attention = None;
                        self.focus_input = true;
                        if quoted && self.page.focus.is_some() {
                            self.post(Command::Browse(self.page.space.id, None));
                        }
                        tx.scroll_to_bottom("messages");
                    }
                    Ok(None) => (),
                }
            }
        }
    }

    fn post(&mut self, command: Command) {
        self.request(command);
    }

    /// Hands a request to the server and reports whether the queue took it.
    fn request(&mut self, command: Command) -> bool {
        if self.pending {
            return false;
        }
        if command.navigates() && self.reply.is_some() && !self.input.text.is_empty() {
            self.error = Some("Send or clear your reply before browsing other tasks.".into());
            return false;
        }
        let sending = matches!(command, Command::Send(..));
        let taken = self
            .session
            .as_ref()
            .is_some_and(|s| s.commands.try_send(command).is_ok());
        if taken {
            self.error = None;
            self.pending = true;
            self.sending = sending;
        } else {
            self.error = Some("Could not send this request. Reopen dux and try again.".into());
        }
        taken
    }

    fn send(&mut self, tx: &mut Tx) {
        if self.pending || self.submit_command(tx) {
            return;
        }
        self.begin_draft();
        let text = self.input.text.trim();
        if text.is_empty() {
            return;
        }
        if self.reply.is_none() && self.page.focus.is_some() {
            self.error = Some("Return to the latest tasks to send a new message.".into());
            return;
        }
        let (target, reply_to) = match self.reply {
            Some(Reply::Steer(id)) => (Some(id), None),
            Some(Reply::Quote(id, _)) => {
                if self.model.is_none() && !self.personal {
                    self.error = Some("Choose a model to reply to a message.".into());
                    self.open_models();
                    return;
                }
                (None, Some(id))
            }
            // Writing in an open thread continues it.
            None => (
                None,
                self.open_thread()
                    .and_then(|thread| thread.last().map(|part| part.message.id)),
            ),
        };
        let model = if target.is_none() {
            self.model.clone()
        } else {
            None
        };
        let message = Message {
            space: self.page.space.id,
            target,
            reply_to,
            attention: model.as_ref().and(self.attention.clone()),
            model,
            text: text.strip_prefix('/').unwrap_or(text).to_owned(),
        };
        let request_id = self
            .retry
            .as_ref()
            .filter(|(prior, _)| prior == &message)
            .map_or_else(Uuid::new_v4, |(_, id)| *id);
        self.retry = Some((message.clone(), request_id));
        self.post(Command::Send(message, request_id));
    }

    fn refresh_pull(&mut self) {
        self.pull_revision = self.pull_revision.wrapping_add(1);
        self.pull_description = false;
        self.check_filter = None;
    }

    fn open_work(&mut self, work: Work) {
        if work != Work::Preview {
            self.preview.stop();
        }
        self.menu = None;
        self.show_activity = false;
        self.show_files = false;
        self.panel_closed = false;
        if self.work != Some(work) {
            if work == Work::PullRequest {
                self.refresh_pull();
            }
            self.hint.clear();
            self.files.reset();
        }
        self.work = Some(work);
    }

    /// Opens the work behind an item from any Space.
    fn attend(&mut self, item: &dux_protocol::NeedsYou) {
        let work = match (item.task, item.run) {
            (Some(task), _) => Work::Task(task),
            (None, Some(run)) => Work::Activity(run),
            (None, None) => Work::Tasks,
        };
        if item.space.id == self.page.space.id {
            self.open_work(work);
        } else {
            self.post(Command::Browse(item.space.id, None));
            self.opening = self.pending.then_some((item.space.id, work));
        }
    }

    fn close_work(&mut self) {
        self.preview.stop();
        self.work = None;
        self.panel_expanded = false;
        self.panel_closed = true;
        if self.menu == Some(Menu::Models) {
            self.menu = None;
        }
        self.search.clear();
        self.focus_input = true;
    }

    fn key(&mut self, event: &KeyEvent, tx: &mut Tx) -> bool {
        if self.connection.busy() || self.session.is_none() || event.key != Key::Escape {
            return false;
        }
        if self.robot.open {
            self.close_robot(tx);
            return true;
        } else if self.browser.is_some() {
            self.browser = None;
            self.error = None;
        } else if self.adding.is_some() {
            self.adding = None;
            self.error = None;
        } else if self.spaces_open {
            self.spaces_open = false;
        } else if self.menu.is_some() {
            self.close_menu(tx);
        } else if self.work.is_some() {
            self.close_work();
        } else if self.quote_jump.is_some() {
            self.return_to_reply(tx);
        } else if self.thread.is_some() && self.reply.is_none() {
            self.thread = None;
        } else {
            self.reply = None;
            self.error = None;
        }
        tx.focus("composer", false);
        true
    }
}

fn main() -> Result<()> {
    let home = dux_local::home()?;
    let personal = env::var("_DUX_PROJECT").as_deref() != Ok("1");
    let name = env::var("_DUX_DESKTOP_SPACE")?;
    let app = AppSpec {
        min_size: Some((360.0, 400.0)),
        setup: Some(State::setup),
        poll: Some(State::poll),
        on_key: Some(State::key),
        ..AppSpec::without_init("dux", (1120.0, 760.0), ui::view)
    };
    let mut state = if dux_client::connection::paired(&home)? {
        State::starting(home, name)?
    } else {
        let client = Client::local(&home)?;
        let space = if personal {
            client.personal_space(&name)?
        } else {
            client.open_space(&env::current_dir()?, &name)?
        };
        let profile = personal.then(|| client.profile()).transpose()?;
        let stream = client.workspace(space.id)?;
        let mut state = State::new(home, stream.page().clone());
        state.connection.load(&state.home)?;
        state.personal = personal;
        if let Some(profile) = profile {
            state.greet(&profile);
            state.model = Some(profile.model);
        }
        state.stream = Some(stream);
        state
    };
    match appearance::load(&state.home) {
        Ok(scheme) => state.scheme = scheme,
        Err(err) => state.theme_error = Some(format!("Could not load theme. {err}")),
    }
    let scheme = state.scheme;
    app.with_state(state).color_scheme(scheme).try_run()?;
    Ok(())
}

#[cfg(test)]
mod tests;
