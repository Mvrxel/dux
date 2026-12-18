//! The command palette: it replaces the chat while open, runs local commands in place and hands
//! account, skill and Code Mode commands to a worker thread.

mod code;
mod menu;
mod slash;
mod worker;

use super::{outbox::Outbox, state, theme::Styles};
use dux_protocol::{Control, RunId};
use menu::HELP;
use opentui::prelude::{
    Align, App, Container, Input, Justify, KeyEvent, Length, ScrollBox, Text, View, Widget,
    WrapMode,
};
use slash::{Account, Slash};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::mpsc::{self, Receiver, SyncSender},
};
use uuid::Uuid;
pub(super) use worker::{Command, Reply, run};

/// A model response: its space, run and attempt.
type Attempt = (i64, RunId, Uuid);

/// Opens settings, or the theme picker when `true`.
type OpenSettings = Box<dyn Fn(&App, bool)>;

enum State {
    Ready,
    Busy,
    Login(String),
}

struct Palette {
    panel: View,
    heading: Text,
    /// The chat, hidden while the palette is open.
    chat: View,
    content: ScrollBox,
    list: Text,
    message: Text,
    hint: Text,
    input: Input,
    composer: Input,
    status: RefCell<State>,
    /// The model response on screen when the palette opened, for `/cancel` and `/resume`.
    selected: Cell<Option<Attempt>>,
    worker: SyncSender<Command>,
    outbox: Rc<Outbox>,
    open_settings: OpenSettings,
}

impl Palette {
    fn fit(&self, app: &App, rows: u16) {
        self.list
            .set_text(menu::lines(app.theme().muted, rows < 10));
        self.hint.visible(rows >= 11);
        self.panel.gap(if rows >= 15 { 1 } else { 0 });
        self.heading.visible(rows >= 12);
    }

    fn show(&self, app: &App, value: &str) {
        let state = self.outbox.state.borrow();
        self.selected.set(state.current().and_then(|entry| {
            entry
                .run
                .chat
                .as_ref()
                .map(|chat| (state.space, entry.run.id, chat.attempt_id))
        }));
        self.panel.max_width(42).visible(true);
        self.chat.visible(false);
        self.message.visible(false);
        self.list
            .visible(true)
            .set_text(menu::lines(app.theme().muted, app.size().1 < 10));
        self.content.max_height(menu::ROWS);
        self.content.scroll_to(0.0, 0.0);
        self.hint.set_text("Enter run    Esc back");
        self.input.visible(true).set_value(value).focus();
    }

    fn hide(&self) {
        self.input.visible(false);
        self.panel.visible(false);
        self.chat.visible(true);
    }

    /// Hides the palette and returns to the composer.
    fn close(&self) {
        self.hide();
        self.composer.focus();
    }

    fn submit(&self, app: &App, value: &str) {
        let outbox = &self.outbox;
        match Slash::parse(value.trim()) {
            Some(Slash::Settings { theme }) => {
                self.hide();
                (self.open_settings)(app, theme);
            }
            Some(Slash::Exit) => app.quit(),
            Some(Slash::Cancel) => self.control(state::Command::Cancel),
            Some(Slash::Resume) => self.control(state::Command::Resume),
            Some(Slash::Skill(skill)) => {
                let mut chat = outbox.state.borrow_mut();
                if chat.model.is_none() || chat.navigating {
                    self.hint
                        .set_text("Open a space and select /model NAME first.");
                    return;
                }
                chat.skill = skill.map(str::to_owned);
                outbox.show_mode(&chat);
                self.close();
            }
            Some(Slash::Model(model)) => {
                outbox.select_model(model);
                self.close();
            }
            Some(Slash::Spaces) => self.spaces(),
            Some(Slash::Space(name)) => {
                if outbox.view(state::Command::Switch(name.to_owned())) {
                    self.close();
                } else {
                    self.hint.set_text("Space switch unavailable. Try again.");
                }
            }
            Some(Slash::Focus(id)) => {
                let space = outbox.state.borrow().space;
                if outbox.view(state::Command::Focus {
                    space,
                    id: Some(id),
                }) {
                    self.close();
                }
            }
            Some(Slash::Code(text)) => {
                let space = outbox.state.borrow().space;
                let run = self.selected.get().map(|(_, id, _)| id);
                self.start(
                    app,
                    Command::Code(space, run, text.to_owned()),
                    "Checking Code Mode…",
                );
            }
            Some(Slash::Skills) => {
                let space = outbox.state.borrow().space;
                self.start(app, Command::Skills(space), "Loading skills…");
            }
            Some(Slash::Account(account)) => {
                if account == Account::Logout {
                    outbox.select_model("off");
                }
                let (command, progress) = account.job();
                self.start(app, command, progress);
            }
            Some(Slash::Usage(usage)) => {
                self.hint.set_text(usage);
            }
            None => {
                self.hint.set_text("Choose a command above or press Esc.");
            }
        }
    }

    /// Cancels or resumes the model response that was on screen when the palette opened.
    fn control(&self, command: fn(i64, RunId, Control) -> state::Command) {
        let Some((space, id, attempt)) = self.selected.get() else {
            self.hint.set_text("Select a model response first.");
            return;
        };
        if self.outbox.post(command(space, id, Control::new(attempt))) {
            self.close();
        } else {
            self.hint.set_text("Busy. Try again.");
        }
    }

    /// Lists the spaces, marking the open one, with `/space ` ready in the input.
    fn spaces(&self) {
        if let Some(page) = &self.outbox.state.borrow().snapshot {
            let names = page
                .names
                .iter()
                .map(|name| {
                    if *name == page.space.name {
                        format!("● {name}")
                    } else {
                        format!("  {name}")
                    }
                })
                .collect::<Vec<_>>()
                .join("\n");
            self.list.visible(false);
            self.panel.max_width(Length::Percent(100.0));
            self.content.max_height(Length::Percent(100.0));
            self.content.scroll_to(0.0, 0.0);
            self.message.visible(true).set_text(names);
            self.hint.set_text("/space NAME    Enter open    Esc back");
            self.input.set_value("/space ");
        }
    }

    /// Sends a command to the worker and shows its progress until the reply arrives.
    fn start(&self, app: &App, command: Command, progress: &str) {
        if self.worker.try_send(command).is_err() {
            self.hint.set_text("Unable to send command. Try again.");
            return;
        }
        *self.status.borrow_mut() = State::Busy;
        app.blur();
        self.input.set_value("").visible(false);
        self.hint.set_text("");
        self.panel.max_width(Length::Percent(100.0));
        self.content.max_height(Length::Percent(100.0));
        self.list.visible(false);
        self.message.visible(true).set_text(progress);
    }

    fn reply(&self, reply: &Reply) {
        match reply {
            Reply::Waiting { url, hint } => {
                *self.status.borrow_mut() = State::Login(url.clone());
                self.message.set_text(format!(
                    "{hint}\nIf the browser cannot reach dux, paste the full redirect URL here.\n\n{url}"
                ));
                self.hint.set_text("y copy link    Esc cancel");
            }
            Reply::Notice(notice) => {
                self.hint.set_text(notice.as_str());
            }
            Reply::Done(result) => {
                *self.status.borrow_mut() = State::Ready;
                self.message.set_text(result.as_str());
                self.hint.set_text(HELP);
            }
        }
        self.content.scroll_to(0.0, 0.0);
    }

    /// Passes a pasted redirect URL to a sign-in that waits for one.
    fn redirect(&self, value: &str) {
        if matches!(*self.status.borrow(), State::Login(_)) {
            if value.len() > 4096 {
                self.hint.set_text("Redirect URL is too long.");
            } else if self
                .worker
                .try_send(Command::Redirect(value.trim().to_owned()))
                .is_err()
            {
                self.hint.set_text("Busy. Try pasting the URL again.");
            } else {
                self.hint.set_text("Verifying sign-in…");
            }
        }
    }

    /// Handles a key, returning whether the palette used it.
    fn key(&self, app: &App, key: &KeyEvent) -> bool {
        if key.matches("/")
            && !self.input.is_focused()
            && (self.panel.is_visible() || self.composer.value().is_empty())
            && matches!(*self.status.borrow(), State::Ready)
        {
            self.show(app, "/");
        } else if !self.panel.is_visible() {
            return false;
        } else if key.matches("esc") {
            let mut state = self.status.borrow_mut();
            match &*state {
                State::Login(_) => {
                    if self.worker.try_send(Command::Cancel).is_ok() {
                        *state = State::Busy;
                        self.message.set_text("Cancelling sign-in…");
                        self.hint.set_text("");
                    } else {
                        self.hint.set_text("Busy. Press Esc again.");
                    }
                }
                State::Busy => (),
                State::Ready => self.close(),
            }
        } else if key.matches("up") {
            self.content.scroll_by(0.0, -1.0);
        } else if key.matches("down") {
            self.content.scroll_by(0.0, 1.0);
        } else if key.matches("y")
            && let State::Login(url) = &*self.status.borrow()
        {
            self.hint.set_text(if app.copy_to_clipboard(url) {
                "Link copied    Esc cancel"
            } else {
                "Select the link to copy it    Esc cancel"
            });
        } else {
            return false;
        }
        true
    }
}

pub(super) fn mount(
    app: &App,
    workflow: &View,
    body: &View,
    composer: &Input,
    open_settings: impl Fn(&App, bool) + 'static,
    styles: &Styles,
    outbox: Rc<Outbox>,
) -> Receiver<Command> {
    let (worker, commands) = mpsc::sync_channel(2);
    let list = styles.text(app, "").wrap(WrapMode::Char);
    let message = styles.text(app, "").wrap(WrapMode::Char).visible(false);
    let content = ScrollBox::new(app)
        .grow(1.0)
        .min_height(0)
        .child(&list)
        .child(&message);
    let hint = styles.muted(app, HELP).shrink(0.0);
    let input = styles.input(app).max_length(512).shrink(0.0);
    let heading = Text::new(app, "Commands").bold();
    styles.bind(&heading, |heading, t| {
        heading.fg(t.accent);
    });
    styles.bind(&list, |list, t| {
        list.set_text(menu::lines(t.muted, list.rect().height <= 7.0));
    });
    let panel = View::new(app)
        .width(Length::Percent(100.0))
        .align_self(Align::Center)
        .justify(Justify::Center)
        .grow(1.0)
        .min_height(0)
        .child(&heading)
        .child(&content)
        .child(&hint)
        .child(&input)
        .visible(false);
    workflow.add(&panel);
    let palette = Rc::new(Palette {
        panel,
        heading,
        chat: body.clone(),
        content,
        list,
        message,
        hint,
        input: input.clone(),
        composer: composer.clone(),
        status: RefCell::new(State::Ready),
        selected: Cell::new(None),
        worker,
        outbox,
        open_settings: Box::new(open_settings),
    });
    palette.fit(app, app.size().1);
    let resize = Rc::clone(&palette);
    app.on_resize(move |cx, _, rows| resize.fit(cx, rows));
    let submit = Rc::clone(&palette);
    input.on_submit(move |cx, value| submit.submit(cx, value));
    let replies = Rc::clone(&palette);
    app.on_message(move |_, reply: &Reply| replies.reply(reply));
    let redirect = Rc::clone(&palette);
    app.on_paste(move |_, value| redirect.redirect(value));
    let pasted = Rc::clone(&palette);
    composer.on_paste(move |cx, text| {
        let text = text.trim();
        if pasted.composer.value().is_empty() && Slash::parse(text).is_some() {
            pasted.show(cx, text);
            cx.stop_propagation();
        }
    });
    app.on_key_capture(move |cx, key| {
        if palette.key(cx, key) {
            cx.stop_propagation();
        }
    });
    commands
}
