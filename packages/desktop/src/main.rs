mod picker;
mod session;
mod ui;

use dux_client::Client;
use dux_protocol::{RunId, SpaceSnapshot};
use picker::{Catalog, Menu};
use rune::{AppSpec, Key, KeyEvent, TextEdit, Tx, Waker};
use session::{Command, Event, Message, Session, selection};
use std::{env, path::PathBuf};
use uuid::Uuid;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

#[derive(Clone, Copy, PartialEq)]
enum Work {
    Tasks,
    Activity(RunId),
}

struct State {
    page: SpaceSnapshot,
    directory: PathBuf,
    home: PathBuf,
    session: Option<Session>,
    input: TextEdit,
    menu: Option<Menu>,
    catalog: Catalog,
    search: TextEdit,
    work: Option<Work>,
    expanded_handoff: Option<RunId>,
    steer: Option<RunId>,
    model: Option<String>,
    pending: bool,
    sending: bool,
    retry: Option<(Message, Uuid)>,
    offline: bool,
    error: Option<String>,
    focus_input: bool,
}

impl State {
    fn new(home: PathBuf, directory: PathBuf, page: SpaceSnapshot) -> Self {
        Self {
            home,
            directory,
            page,
            session: None,
            input: TextEdit::default(),
            menu: None,
            catalog: Catalog::Idle,
            search: TextEdit::default(),
            work: None,
            expanded_handoff: None,
            steer: None,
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
        self.session = Some(Session::start(
            self.home.clone(),
            selection(&self.page),
            wake,
        ));
    }

    fn poll(&mut self, _: f64, tx: &mut Tx) -> bool {
        let mut changed = false;
        while let Some(event) = self.session.as_ref().and_then(|s| s.events.try_recv().ok()) {
            self.receive(event, tx);
            changed = true;
        }
        if std::mem::take(&mut self.focus_input) {
            tx.focus("composer", false);
            changed = true;
        }
        changed
    }

    fn receive(&mut self, event: Event, tx: &mut Tx) {
        match event {
            Event::Live(page) => {
                if selection(&page) == selection(&self.page) {
                    self.offline = false;
                    self.page = page;
                }
            }
            Event::Offline => self.offline = true,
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
                    Err(error) => self.error = Some(error.to_string()),
                    Ok(Some(page)) => {
                        self.page = page;
                        self.offline = false;
                        self.steer = None;
                        self.close_work();
                        self.menu = None;
                        tx.scroll_to_bottom("messages");
                    }
                    Ok(None) if sending => {
                        self.retry = None;
                        self.input.clear();
                        self.steer = None;
                        self.focus_input = true;
                        tx.scroll_to_bottom("messages");
                    }
                    Ok(None) => (),
                }
            }
        }
    }

    fn post(&mut self, command: Command) {
        if self.pending {
            return;
        }
        if matches!(command, Command::Browse(..))
            && self.steer.is_some()
            && !self.input.text.is_empty()
        {
            self.error = Some("Send or clear your reply before browsing other tasks.".into());
            return;
        }
        let sending = matches!(command, Command::Send(..));
        if self
            .session
            .as_ref()
            .is_some_and(|s| s.commands.try_send(command).is_ok())
        {
            self.error = None;
            self.pending = true;
            self.sending = sending;
        } else {
            self.error = Some("Could not send this request. Reopen dux and try again.".into());
        }
    }

    fn send(&mut self, tx: &mut Tx) {
        if self.pending || self.submit_command(tx) {
            return;
        }
        let text = self.input.text.trim();
        if text.is_empty() {
            return;
        }
        if self.steer.is_none() && self.page.focus.is_some() {
            self.error = Some("Return to the latest tasks to send a new message.".into());
            return;
        }
        let message = Message {
            space: self.page.space.id,
            target: self.steer,
            model: if self.steer.is_none() {
                self.model.clone()
            } else {
                None
            },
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

    fn close_work(&mut self) {
        self.work = None;
        self.search.clear();
        self.focus_input = true;
    }

    fn key(&mut self, event: &KeyEvent, tx: &mut Tx) -> bool {
        if event.key != Key::Escape {
            return false;
        }
        if self.menu.is_some() {
            self.close_menu(tx);
        } else if self.work.is_some() {
            self.close_work();
        } else {
            self.steer = None;
            self.error = None;
        }
        tx.focus("composer", false);
        true
    }
}

fn main() -> Result<()> {
    let home = dux_local::home()?;
    let directory = env::current_dir()?;
    let client = Client::discover(&home)?;
    let name = env::var("_DUX_DESKTOP_SPACE")?;
    let space = client.open_space(&directory, &name)?;
    let page = client.space(space.id, None)?;
    let app = AppSpec {
        min_size: Some((360.0, 400.0)),
        setup: Some(State::setup),
        poll: Some(State::poll),
        on_key: Some(State::key),
        ..AppSpec::without_init("dux", (1120.0, 760.0), ui::view)
    };
    app.with_state(State::new(home, directory, page))
        .try_run()?;
    Ok(())
}

#[cfg(test)]
mod tests;
