use super::theme::Styles;
use dux_client::{Client, chatgpt};
use opentui::prelude::{
    Align, App, AppProxy, Container, Input, Justify, Length, ScrollBox, Span, Stylize, Text, View,
    Widget, WrapMode,
};
use std::{
    cell::RefCell,
    path::PathBuf,
    rc::Rc,
    sync::mpsc::{self, Receiver, RecvTimeoutError},
    thread,
    time::Duration,
};

const SETTINGS: &str = "/settings";
const THEME: &str = "/theme";
const EXIT: &str = "/exit";
const HELP: &str = "/ commands    Esc back";
const LOCAL: [(&str, &str); 11] = [
    ("/cancel", "Stop the focused reply"),
    ("/resume", "Start a new attempt"),
    ("/skills", "List · /skill NAME to use"),
    ("/model NAME", "Enable chat · off to stop"),
    (SETTINGS, "Appearance"),
    (THEME, "Choose theme"),
    ("/spaces", "List spaces"),
    ("/space NAME", "Open or create"),
    ("/scripts", "List · /run REF"),
    ("/calls", "Inspect · /save NAME"),
    ("/runs", "Background · /focus ID"),
];
const COMPACT: [(&str, &str); 2] = [(SETTINGS, THEME), ("/space NAME", "/spaces")];
const MENU: [(&str, &str); 5] = [
    ("/connect", "ChatGPT sign-in"),
    ("/status", "Account status"),
    ("/models", "List models"),
    ("/logout", "Sign out"),
    (EXIT, "Quit dux"),
];

fn menu(muted: opentui::prelude::Color, compact: bool) -> Vec<Span<'static>> {
    let local = if compact {
        COMPACT.as_slice()
    } else {
        LOCAL.as_slice()
    };
    local
        .iter()
        .chain(&MENU)
        .enumerate()
        .flat_map(|(i, (name, description))| {
            let newline = if i == 0 { "" } else { "\n" };
            [format!("{newline}{name:<12}").bold(), description.fg(muted)]
        })
        .collect()
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Command {
    Login,
    Status,
    Models,
    Skills(i64),
    Code(i64, Option<dux_protocol::RunId>, String),
    Logout,
    Redirect(String),
    Cancel,
}

fn action(value: &str) -> Option<(Command, &'static str)> {
    match value {
        "/connect" => Some((Command::Login, "Starting sign-in…")),
        "/status" => Some((Command::Status, "Checking connection…")),
        "/models" => Some((Command::Models, "Loading models…")),
        "/logout" => Some((Command::Logout, "Signing out…")),
        _ => None,
    }
}

/// Whether pasted text is a command, so the palette opens with it instead of the composer.
fn recognized(text: &str) -> bool {
    matches!(
        text,
        EXIT | SETTINGS | THEME | "/space" | "/spaces" | "/cancel" | "/resume" | "/skills"
    ) || ["/space ", "/model ", "/skill ", "/focus "]
        .iter()
        .any(|prefix| text.starts_with(prefix))
        || super::code::accepts(text)
        || action(text).is_some()
}

enum Reply {
    Waiting { url: String, hint: String },
    Notice(String),
    Done(String),
}

pub(super) fn run(proxy: AppProxy, home: PathBuf, commands: Receiver<Command>) {
    thread::spawn(move || {
        while let Ok(command) = commands.recv() {
            if matches!(command, Command::Cancel | Command::Redirect(_)) {
                continue;
            }
            let response = match perform(&proxy, &home, &commands, command) {
                Ok(text) => text,
                Err(error) => error.to_string(),
            };
            if proxy.send(Reply::Done(response)).is_err() {
                break;
            }
        }
    });
}

fn perform(
    proxy: &AppProxy,
    home: &std::path::Path,
    commands: &Receiver<Command>,
    command: Command,
) -> Result<String, Box<dyn std::error::Error + Send + Sync>> {
    let client = Client::discover(home)?;
    match command {
        Command::Status => return Ok(client.account()?.to_string()),
        Command::Models => return Ok(chatgpt::model_list(&client.models()?)),
        Command::Code(space, run, text) => return super::code::perform(&client, space, run, &text),
        Command::Skills(space) => {
            let skills = client.chat(space).skills()?;
            if skills.is_empty() {
                return Ok("No skills found in .agents/skills.".to_owned());
            }
            let mut lines = vec!["Select with /skill NAME. Clear with /skill off.".to_owned()];
            lines.extend(
                skills
                    .iter()
                    .map(|s| format!("{}  ·  {}", s.name, s.description)),
            );
            return Ok(lines.join("\n"));
        }
        Command::Logout => return Ok(client.logout()?.to_string()),
        Command::Login => (),
        Command::Cancel | Command::Redirect(_) => return Err("No pending sign-in.".into()),
    }
    let login = client.login()?;
    let hint = match chatgpt::open_browser(&login) {
        Ok(()) => "Continue with ChatGPT in your browser.".to_owned(),
        Err(error) => format!("Cannot launch the browser ({error}). Open the link below."),
    };
    proxy.send(Reply::Waiting {
        url: login.url,
        hint,
    })?;
    loop {
        if let Some(account) = client.login_result(login.id)? {
            return Ok(account.to_string());
        }
        match commands.recv_timeout(Duration::from_millis(500)) {
            Ok(Command::Redirect(url)) => {
                if let Err(error) = client.submit_redirect(login.id, url) {
                    proxy.send(Reply::Notice(error.to_string()))?;
                }
            }
            Err(RecvTimeoutError::Timeout) => (),
            _ => {
                client.cancel_login(login.id)?;
                return Ok("Sign-in cancelled.".into());
            }
        }
    }
}

enum State {
    Ready,
    Busy,
    Login(String),
}

pub(super) fn mount(
    app: &App,
    workflow: &View,
    body: &View,
    composer: &Input,
    open_settings: impl Fn(&App, bool) + 'static,
    styles: &Styles,
    outbox: Rc<super::Outbox>,
) -> Receiver<Command> {
    let (send, commands) = mpsc::sync_channel(2);
    let status = Rc::new(RefCell::new(State::Ready));
    let commands_list = styles.text(app, "").wrap(WrapMode::Char);
    let message = styles.text(app, "").wrap(WrapMode::Char).visible(false);
    let content = ScrollBox::new(app)
        .grow(1.0)
        .min_height(0)
        .child(&commands_list)
        .child(&message);
    let hint = styles.muted(app, HELP).shrink(0.0);
    let input = styles.input(app).max_length(512).shrink(0.0);
    let heading = Text::new(app, "Commands").bold();
    styles.bind(&heading, |heading, t| {
        heading.fg(t.accent);
    });
    styles.bind(&commands_list, |list, t| {
        list.set_text(menu(t.muted, list.rect().height <= 7.0));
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
    let responsive = panel.clone();
    let menu_hint = hint.clone();
    let list = commands_list.clone();
    let fit = move |app: &App, rows| {
        list.set_text(menu(app.theme().muted, rows < 10));
        menu_hint.visible(rows >= 11);
        responsive.gap(if rows >= 15 { 1 } else { 0 });
        heading.visible(rows >= 12);
    };
    fit(app, app.size().1);
    app.on_resize(move |cx, _, rows| fit(cx, rows));

    let state = status.clone();
    let info = hint.clone();
    let text = message.clone();
    let field = input.clone();
    let submit = send.clone();
    let results = panel.clone();
    let output = content.clone();
    let hide_menu = {
        let panel = panel.clone();
        let body = body.clone();
        let input = input.clone();
        move || {
            input.visible(false);
            panel.visible(false);
            body.visible(true);
        }
    };
    let hide = hide_menu.clone();
    let chat_input = composer.clone();
    let list = commands_list.clone();
    let selected = Rc::new(std::cell::Cell::new(None));
    let target = Rc::clone(&selected);
    let chat_state = Rc::clone(&outbox.state);
    input.on_submit(move |cx, value| {
        let value = value.trim();
        if matches!(value, SETTINGS | THEME) {
            hide();
            open_settings(cx, value == THEME);
            return;
        }
        if value == EXIT {
            cx.quit();
            return;
        }
        if matches!(value, "/cancel" | "/resume") {
            let Some((space, id, attempt)) = target.get() else {
                info.set_text("Select a model response first.");
                return;
            };
            let input = dux_protocol::Control::new(attempt);
            let command = if value == "/cancel" {
                super::Command::Cancel(space, id, input)
            } else {
                super::Command::Resume(space, id, input)
            };
            if outbox.post(command) {
                hide();
                chat_input.focus();
            } else {
                info.set_text("Busy. Try again.");
            }
            return;
        }
        if let Some(skill) = value.strip_prefix("/skill ") {
            let mut chat = outbox.state.borrow_mut();
            if chat.model.is_none() || chat.navigating {
                info.set_text("Open a space and select /model NAME first.");
                return;
            }
            chat.skill = (skill != "off").then(|| skill.trim().to_owned());
            outbox.show_mode(&chat);
            hide();
            chat_input.focus();
            return;
        }
        if let Some(model) = value.strip_prefix("/model ") {
            let model = model.trim();
            if model.is_empty() || model.contains(char::is_whitespace) {
                info.set_text("Use /model NAME or /model off");
                return;
            }
            outbox.select_model(model);
            hide();
            chat_input.focus();
            return;
        }
        if value == "/logout" {
            outbox.select_model("off");
        }
        if value == "/spaces" || value == "/space" {
            if let Some(page) = &outbox.state.borrow().snapshot {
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
                list.visible(false);
                results.max_width(Length::Percent(100.0));
                output.max_height(Length::Percent(100.0));
                output.scroll_to(0.0, 0.0);
                text.visible(true).set_text(names);
                info.set_text("/space NAME    Enter open    Esc back");
                field.set_value("/space ");
            }
            return;
        }
        if let Some(name) = value.strip_prefix("/space ") {
            if outbox.view(super::Command::Switch(name.trim().to_owned())) {
                hide();
                chat_input.focus();
            } else {
                info.set_text("Space switch unavailable. Try again.");
            }
            return;
        }
        if let Some(number) = value.strip_prefix("/focus ") {
            let Ok(id) = number.parse::<i64>() else {
                info.set_text("Use /focus ID");
                return;
            };
            let space = outbox.state.borrow().space;
            if outbox.view(super::Command::Focus {
                space,
                id: Some(dux_protocol::RunId(id)),
            }) {
                hide();
                chat_input.focus();
            }
            return;
        }
        let selected = if super::code::accepts(value) {
            let chat = outbox.state.borrow();
            Some((
                Command::Code(
                    chat.space,
                    target.get().map(|(_, id, _)| id),
                    value.to_owned(),
                ),
                "Checking Code Mode…",
            ))
        } else if value == "/skills" {
            Some((
                Command::Skills(outbox.state.borrow().space),
                "Loading skills…",
            ))
        } else {
            action(value)
        };
        let Some((command, progress)) = selected else {
            info.set_text("Choose a command above or press Esc.");
            return;
        };
        if submit.try_send(command).is_err() {
            info.set_text("Unable to send command. Try again.");
            return;
        }
        *state.borrow_mut() = State::Busy;
        cx.blur();
        field.set_value("").visible(false);
        info.set_text("");
        results.max_width(Length::Percent(100.0));
        output.max_height(Length::Percent(100.0));
        list.visible(false);
        text.visible(true).set_text(progress);
    });

    let state = status.clone();
    let text = message.clone();
    let info = hint.clone();
    let scroll = content.clone();
    app.on_message(move |_, reply: &Reply| {
        match reply {
            Reply::Waiting { url, hint } => {
                *state.borrow_mut() = State::Login(url.clone());
                text.set_text(format!("{hint}\nIf the browser cannot reach dux, paste the full redirect URL here.\n\n{url}"));
                info.set_text("y copy link    Esc cancel");
            }
            Reply::Notice(notice) => { info.set_text(notice.as_str()); }
            Reply::Done(result) => {
                *state.borrow_mut() = State::Ready;
                text.set_text(result.as_str());
                info.set_text(HELP);
            }
        }
        scroll.scroll_to(0.0, 0.0);
    });

    let state = status.clone();
    let paste = send.clone();
    let info = hint.clone();
    app.on_paste(move |_, value| {
        if matches!(*state.borrow(), State::Login(_)) {
            if value.len() > 4096 {
                info.set_text("Redirect URL is too long.");
            } else if paste
                .try_send(Command::Redirect(value.trim().to_owned()))
                .is_err()
            {
                info.set_text("Busy. Try pasting the URL again.");
            } else {
                info.set_text("Verifying sign-in…");
            }
        }
    });

    let show_menu = {
        let panel = panel.clone();
        let body = body.clone();
        let message = message.clone();
        let content = content.clone();
        let hint = hint.clone();
        let input = input.clone();
        move |app: &App, value: &str| {
            let state = chat_state.borrow();
            selected.set(state.current().and_then(|entry| {
                entry
                    .run
                    .chat
                    .as_ref()
                    .map(|chat| (state.space, entry.run.id, chat.attempt_id))
            }));
            panel.max_width(42).visible(true);
            body.visible(false);
            message.visible(false);
            commands_list
                .visible(true)
                .set_text(menu(app.theme().muted, app.size().1 < 10));
            content.max_height(LOCAL.len() + MENU.len());
            content.scroll_to(0.0, 0.0);
            hint.set_text("Enter run    Esc back");
            input.visible(true).set_value(value).focus();
        }
    };
    let pasted = show_menu.clone();
    let chat = composer.clone();
    composer.on_paste(move |cx, text| {
        let text = text.trim();
        if chat.value().is_empty() && recognized(text) {
            pasted(cx, text);
            cx.stop_propagation();
        }
    });

    let composer = composer.clone();
    app.on_key_capture(move |cx, key| {
        if key.matches("/")
            && !input.is_focused()
            && (panel.is_visible() || composer.value().is_empty())
            && matches!(*status.borrow(), State::Ready)
        {
            show_menu(cx, "/");
        } else if !panel.is_visible() {
            return;
        } else if key.matches("esc") {
            let mut state = status.borrow_mut();
            match &*state {
                State::Login(_) => {
                    if send.try_send(Command::Cancel).is_ok() {
                        *state = State::Busy;
                        message.set_text("Cancelling sign-in…");
                        hint.set_text("");
                    } else {
                        hint.set_text("Busy. Press Esc again.");
                    }
                }
                State::Busy => (),
                State::Ready => {
                    hide_menu();
                    composer.focus();
                }
            }
        } else if key.matches("up") {
            content.scroll_by(0.0, -1.0);
        } else if key.matches("down") {
            content.scroll_by(0.0, 1.0);
        } else if key.matches("y")
            && let State::Login(url) = &*status.borrow()
        {
            hint.set_text(if cx.copy_to_clipboard(url) {
                "Link copied    Esc cancel"
            } else {
                "Select the link to copy it    Esc cancel"
            });
        } else {
            return;
        }
        cx.stop_propagation();
    });
    commands
}

#[cfg(test)]
mod tests {
    use super::{Command, Reply};
    use opentui::testing::TestApp;

    #[test]
    fn settings_is_a_local_command_and_returns_to_the_chat() {
        for paste in [false, true] {
            let app = TestApp::new(80, 24);
            let (tasks, sent) = std::sync::mpsc::sync_channel(1);
            let accounts = crate::mount(&app, tasks, "reviewed".into(), 1);
            if paste {
                app.paste("/settings");
            } else {
                app.type_text("/settings");
            }
            assert!(app.text().contains("Appearance"));
            app.press("enter");
            assert!(app.text().contains("Theme"));
            app.press("esc");
            app.type_text("Start");
            app.press("enter");
            assert!(
                matches!(sent.try_recv(), Ok(crate::Command::Start(_, task)) if task.task == "Start")
            );
            assert!(accounts.try_recv().is_err());
        }
    }

    #[test]
    fn a_command_pasted_into_a_draft_or_inside_other_text_stays_in_the_composer() {
        for (typed, pasted) in [("Fix ", "/exit"), ("", "see /exit"), ("", "/exits")] {
            let app = TestApp::new(80, 24);
            let (tasks, sent) = std::sync::mpsc::sync_channel(1);
            let commands = crate::mount(&app, tasks, "reviewed".into(), 1);
            app.type_text(typed);
            app.paste(pasted);
            assert!(!app.text().contains("Commands"), "{typed}{pasted}");
            app.press("enter");
            assert!(!app.is_quitting());
            let text = format!("{typed}{pasted}");
            assert!(
                matches!(sent.try_recv(), Ok(crate::Command::Start(_, task)) if task.task == text)
            );
            assert!(commands.try_recv().is_err());
        }
    }

    #[test]
    fn exit_quits_only_the_terminal_on_enter() {
        for paste in [false, true] {
            let app = TestApp::new(80, 24);
            let (tasks, sent) = std::sync::mpsc::sync_channel(1);
            let commands = crate::mount(&app, tasks, "reviewed".into(), 1);
            if paste {
                app.paste("/exit");
            } else {
                app.press("/");
                assert!(app.text().contains("/exit"));
                app.type_text("exit");
            }
            assert!(!app.is_quitting());
            app.press("enter");
            assert!(app.is_quitting());
            assert!(sent.try_recv().is_err());
            assert!(commands.try_recv().is_err());
        }
    }

    #[test]
    fn small_terminals_keep_the_command_input_and_results_visible() {
        let app = TestApp::new(32, 8);
        let (tasks, sent) = std::sync::mpsc::sync_channel(1);
        let commands = crate::mount(&app, tasks, "reviewed".into(), 1);
        let screen = app.text();
        assert!(
            screen.contains("Settings") && screen.contains("/ commands"),
            "{screen}"
        );
        app.press("/");
        app.type_text("status");
        let screen = app.text();
        assert!(
            screen.contains("/status") && screen.contains("/exit"),
            "{screen}"
        );
        app.press("enter");
        assert_eq!(
            commands.try_recv().expect("status command"),
            Command::Status
        );
        app.proxy()
            .send(Reply::Done("Signed out".into()))
            .expect("status reply");
        let screen = app.text();
        assert!(screen.contains("Signed out"), "{screen}");
        assert!(sent.try_recv().is_err());
    }

    #[test]
    fn slash_commands_can_connect_check_models_and_sign_out_without_losing_the_run() {
        let app = TestApp::new(80, 24);
        let (tasks, sent) = std::sync::mpsc::sync_channel(1);
        let commands = crate::mount(&app, tasks, "reviewed".into(), 1);
        let send = |update| {
            app.proxy()
                .send(update)
                .expect("account response should arrive")
        };
        app.proxy()
            .send(crate::tests::snapshot(None))
            .expect("workflow should appear");
        let command = |name, expected| {
            app.press("/");
            assert!(app.text().contains("/connect"), "{}", app.text());
            app.type_text(name);
            app.press("enter");
            assert_eq!(
                commands
                    .try_recv()
                    .expect("command should reach the worker"),
                expected
            );
        };
        command("connect", Command::Login);
        send(Reply::Waiting {
            url: "https://auth.openai.com/".into(),
            hint: "Continue with ChatGPT".into(),
        });
        assert!(app.text().contains("copy link"));
        app.paste("http://127.0.0.1/auth/callback?code=private");
        assert_eq!(
            commands.try_recv().expect("pasted redirect"),
            Command::Redirect("http://127.0.0.1/auth/callback?code=private".into())
        );
        assert!(!app.text().contains("private"));
        send(Reply::Done("Connected".into()));
        assert!(app.text().contains("Connected"));
        command("status", Command::Status);
        send(Reply::Done("Connected".into()));
        assert!(app.text().contains("Connected"));
        command("models", Command::Models);
        send(Reply::Done("Test model".into()));
        assert!(app.text().contains("Test model"));
        command("logout", Command::Logout);
        send(Reply::Done("Signed out".into()));
        assert!(app.text().contains("Signed out"));
        app.press("esc");
        assert!(app.text().contains("What should we work on?"));
        app.paste("/status");
        app.press("enter");
        assert_eq!(
            commands.try_recv().expect("pasted status command"),
            Command::Status
        );
        send(Reply::Done("Signed out".into()));
        assert!(app.text().contains("Signed out"));
        app.press("esc");
        assert!(sent.try_recv().is_err());
        app.type_text("Check src/lib.rs");
        app.press("enter");
        assert!(
            matches!(sent.try_recv(), Ok(crate::Command::Start(_, task)) if task.task == "Check src/lib.rs")
        );
    }
}
