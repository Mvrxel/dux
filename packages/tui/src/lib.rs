mod dev_tools;

use dux_client::Client;
use dux_protocol::{Decision, Run, RunId, Start, Status};
use opentui::prelude::{
    Align, App, AppOptions, AppProxy, Color, Container, Edge, Input, Justify, ScrollBox, Sides,
    Span, Stylize, Text, View, Widget, WrapMode,
};
use std::{
    cell::RefCell,
    path::{Path, PathBuf},
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicI64, Ordering},
        mpsc,
    },
    thread,
    time::Duration,
};
use uuid::Uuid;

const AMBER: Color = Color::hex(0xb45309);
const WHITE: Color = Color::hex(0xffffff);
const BUBBLE_BG: Color = Color::hex(0x3b2a12);
const BUBBLE_FG: Color = Color::hex(0xf6dcb4);
/// The follow target that means the newest run. Run numbers start at 1.
const LATEST: i64 = 0;

enum Update {
    Snapshot {
        following: i64,
        run: Option<Arc<Run>>,
    },
    Offline,
    /// A message the server did not accept. `retry` holds a task and the request ID it was sent with.
    Failed {
        retry: Option<(Uuid, String)>,
        error: String,
    },
}

enum Command {
    Start(Start),
    Decide { id: RunId, decision: Decision },
}

pub fn watch(
    client: Client,
    home: PathBuf,
    id: Option<RunId>,
    workflow: String,
) -> opentui::Result<()> {
    let app = App::new(AppOptions::default())?;
    let target = Arc::new(AtomicI64::new(id.map_or(LATEST, |id| id.0)));
    let (commands, queue) = mpsc::sync_channel(8);
    mount(&app, Arc::clone(&target), commands, workflow);
    let (proxy, followed, following_home) = (app.proxy(), Arc::clone(&target), home.clone());
    thread::spawn(move || follow(client, &following_home, &followed, &proxy));
    let proxy = app.proxy();
    thread::spawn(move || deliver(&home, queue, &target, &proxy));
    app.run()
}

/// Streams snapshots of the target run to the UI and reconnects after the server goes away.
fn follow(mut client: Client, home: &Path, target: &AtomicI64, proxy: &AppProxy) {
    loop {
        let following = target.load(Ordering::Relaxed);
        let id = (following != LATEST).then_some(RunId(following));
        let result = client.follow(
            id,
            |run| {
                Ok(proxy.send(Update::Snapshot {
                    following,
                    run: run.map(Arc::new),
                })?)
            },
            || target.load(Ordering::Relaxed) == following,
        );
        if result.is_ok() {
            continue;
        }
        if proxy.send(Update::Offline).is_err() {
            return;
        }
        loop {
            thread::sleep(Duration::from_secs(1));
            if let Ok(next) = Client::discover(home) {
                client = next;
                break;
            }
        }
    }
}

/// Sends what the user typed to the server, off the UI thread.
fn deliver(home: &Path, queue: mpsc::Receiver<Command>, target: &AtomicI64, proxy: &AppProxy) {
    for command in queue {
        let update = match command {
            Command::Start(start) => {
                let retry = (start.request_id, start.task.clone());
                match Client::discover(home).and_then(|client| client.start(start)) {
                    // A view opened on one run moves to the chat the user just started.
                    Ok(run) if target.load(Ordering::Relaxed) != LATEST => {
                        target.store(run.id.0, Ordering::Relaxed);
                        Update::Snapshot {
                            following: run.id.0,
                            run: Some(Arc::new(run)),
                        }
                    }
                    Ok(_) => continue,
                    Err(error) => Update::Failed {
                        retry: Some(retry),
                        error: error.to_string(),
                    },
                }
            }
            Command::Decide { id, decision } => {
                match Client::discover(home).and_then(|client| client.answer(id, decision)) {
                    Ok(_) => continue,
                    Err(error) => Update::Failed {
                        retry: None,
                        error: error.to_string(),
                    },
                }
            }
        };
        if proxy.send(update).is_err() {
            return;
        }
    }
}

#[derive(Default)]
struct State {
    run: Option<Arc<Run>>,
    updates_open: bool,
    draft_open: bool,
    retry: Option<(Uuid, String)>,
}

impl State {
    fn pending(&self) -> Option<(RunId, Uuid)> {
        let run = self.run.as_ref()?;
        match run.status {
            Status::AwaitingApproval { approval } => Some((run.id, approval)),
            _ => None,
        }
    }
}

struct Chat {
    title: Text,
    welcome: View,
    task: Text,
    task_row: View,
    first: View,
    updates_toggle: Text,
    updates: View,
    updates_text: Text,
    second: View,
    second_text: Text,
    card_title: Text,
    card_body: Text,
    choices: Text,
    decision: Text,
    decision_row: View,
    third: View,
    third_text: Text,
    typing: Text,
    input: Input,
    muted: Color,
    accent: Color,
}

impl Chat {
    fn render(&self, state: &State) {
        let run = state.run.as_deref();
        self.welcome.visible(run.is_none());
        for part in [&self.task_row, &self.first] {
            part.visible(run.is_some());
        }
        let Some(run) = run else {
            self.title.set_text("");
            for part in [&self.second, &self.decision_row, &self.third] {
                part.visible(false);
            }
            self.typing.visible(false);
            self.input.placeholder("Message dux");
            return;
        };
        let pending = state.pending().is_some();
        let decided = match run.status {
            Status::Approved => Some(true),
            Status::Rejected => Some(false),
            _ => None,
        };
        self.title.set_text(vec![
            "›  ".fg(self.muted),
            format!("#{}  {}", run.id, run.task).bold(),
        ]);
        self.task.set_text(run.task.as_str());

        let count = run.history.len();
        self.updates_toggle.set_text(format!(
            "↳ {count} {} · Ctrl+T to {}",
            if count == 1 { "update" } else { "updates" },
            if state.updates_open { "close" } else { "open" },
        ));
        self.updates.visible(state.updates_open);
        self.updates_text.set_text(run.history.join("\n"));

        self.second.visible(!run.draft.is_empty());
        self.second_text.set_text(if pending {
            "The handoff is ready. Approve it?"
        } else if decided.is_some() {
            "The handoff is ready."
        } else {
            "Here is the draft so far."
        });
        self.card_title.set_text(vec![
            "▪ ".fg(self.accent),
            "handoff.md".bold(),
            format!(
                "  {} lines · Ctrl+O to {}",
                run.draft.lines().count(),
                if state.draft_open { "close" } else { "open" },
            )
            .fg(self.muted),
        ]);
        self.card_body.visible(state.draft_open);
        self.card_body.set_text(run.draft.as_str());
        self.choices.visible(pending);

        self.decision_row.visible(decided.is_some());
        self.third.visible(decided.is_some());
        match decided {
            Some(true) => {
                self.decision.set_text("Approve");
                self.third_text
                    .set_text(format!("Approved. Export it with dux export {}.", run.id));
            }
            Some(false) => {
                self.decision.set_text("Reject");
                self.third_text
                    .set_text("Rejected. Nothing will be exported.");
            }
            None => (),
        }
        self.typing.visible(!pending && decided.is_none());
        self.input.placeholder(if pending {
            "Reply y to approve or n to reject"
        } else {
            "Message dux"
        });
    }
}

/// Whether a reply answers a pending approval, and how.
fn answer(reply: &str) -> Option<bool> {
    match reply.to_ascii_lowercase().as_str() {
        "y" | "yes" | "approve" => Some(true),
        "n" | "no" | "reject" => Some(false),
        _ => None,
    }
}

fn mount(app: &App, target: Arc<AtomicI64>, commands: mpsc::SyncSender<Command>, workflow: String) {
    let theme = app.theme();
    let avatar = || " D ".bg(AMBER).fg(WHITE).bold();
    let key = |label: &'static str| -> Span<'static> {
        label.bg(theme.highlight_bg).fg(theme.warning).bold()
    };
    let reply = |body: &View| {
        View::new(app)
            .child(&Text::new(
                app,
                vec![avatar(), " dux".fg(theme.warning).bold()],
            ))
            .child(&body.padding_edge(Edge::Left, 4))
    };
    let bubble = |text: &Text| {
        View::new(app)
            .row()
            .justify(Justify::End)
            .padding_edge(Edge::Left, 8)
            .child(
                &View::new(app)
                    .bg(BUBBLE_BG)
                    .padding_x(1)
                    .shrink(1.0)
                    .min_width(0)
                    .child(&text.fg(BUBBLE_FG)),
            )
    };

    let title = Text::new(app, "")
        .wrap(WrapMode::None)
        .grow(1.0)
        .min_width(0)
        .height(1);
    let status = Text::new(app, "").fg(theme.muted).shrink(0.0);
    let connection = Text::new(app, "Connecting").fg(theme.muted).shrink(0.0);
    let header = View::new(app)
        .row()
        .gap(2)
        .border_sides(Sides::BOTTOM)
        .shrink(0.0)
        .child(&Text::new(app, vec![avatar(), "  dux".bold()]).shrink(0.0))
        .child(&title)
        .child(&status)
        .child(&connection);

    let welcome = reply(
        &View::new(app)
            .child(&Text::new(app, "What should we work on?"))
            .child(
                &Text::new(
                    app,
                    "Write the goal, then the steps after semicolons.\nShip a fix; Reproduce the bug; Test the retry",
                )
                .fg(theme.muted),
            ),
    );
    let task = Text::new(app, "");
    let task_row = bubble(&task);

    let updates_toggle = Text::new(app, "").fg(theme.muted);
    let updates_text = Text::new(app, "").fg(theme.muted);
    let updates = View::new(app)
        .border_sides(Sides::LEFT)
        .padding_edge(Edge::Left, 1)
        .child(&updates_text);
    let first = reply(
        &View::new(app)
            .child(&Text::new(app, "On it."))
            .child(&updates_toggle)
            .child(&updates),
    );

    let second_text = Text::new(app, "");
    let card_title = Text::new(app, "");
    let card_body = Text::new(app, "").margin_edge(Edge::Top, 1);
    let choices = Text::new(
        app,
        vec![
            " y ".bg(AMBER).fg(WHITE).bold(),
            " Approve   ".into(),
            key(" n "),
            " Reject".into(),
        ],
    )
    .margin_edge(Edge::Top, 1);
    let second = reply(
        &View::new(app)
            .child(&second_text)
            .child(
                &View::new(app)
                    .bg(theme.surface)
                    .padding_x(1)
                    .align_self(Align::Start)
                    .child(&card_title)
                    .child(&card_body),
            )
            .child(&choices),
    );

    let decision = Text::new(app, "");
    let decision_row = bubble(&decision);
    let third_text = Text::new(app, "");
    let third = reply(&View::new(app).child(&third_text));
    let typing = Text::new(app, vec![avatar(), " dux is typing…".fg(theme.muted)]);

    let body = ScrollBox::new(app)
        .grow(1.0)
        .min_height(0)
        .sticky(true)
        .scrollbars(false)
        .child(
            &View::new(app)
                .gap(1)
                .padding_edge(Edge::Top, 1)
                .child(&welcome)
                .child(&task_row)
                .child(&first)
                .child(&second)
                .child(&decision_row)
                .child(&third)
                .child(&typing),
        );

    let notice = Text::new(app, "").fg(theme.error).visible(false);
    let input = Input::new(app)
        .max_length(512)
        .colors(theme.foreground, theme.input_bg)
        .focused_colors(theme.foreground, theme.input_bg)
        .grow(1.0)
        .min_width(0);
    let composer = View::new(app)
        .row()
        .bg(theme.input_bg)
        .padding_x(1)
        .shrink(0.0)
        .child(&Text::new(app, "› ").fg(theme.warning).shrink(0.0))
        .child(&input);
    let conversation = View::new(app)
        .padding_x(2)
        .grow(1.0)
        .min_height(0)
        .min_width(0)
        .child(&header)
        .child(&body)
        .child(&notice)
        .child(&composer);
    // The composer gives up its breathing room when the dev tools leave the chat only a few rows.
    conversation.on_resize(move |_, rect| {
        let space = u16::from(rect.height >= 12.0);
        composer.padding_y(space).margin_edge(Edge::Top, space);
    });
    dev_tools::mount(
        app,
        &conversation,
        status,
        &[
            (" Enter ", " send "),
            (" Ctrl+T ", " updates "),
            (" Ctrl+O ", " draft "),
        ],
    );
    app.focus(&input);

    let chat = Rc::new(Chat {
        title,
        welcome,
        task,
        task_row,
        first,
        updates_toggle,
        updates,
        updates_text,
        second,
        second_text,
        card_title,
        card_body,
        choices,
        decision,
        decision_row,
        third,
        third_text,
        typing,
        input: input.clone(),
        muted: theme.muted,
        accent: theme.warning,
    });
    let state = Rc::new(RefCell::new(State::default()));
    chat.render(&state.borrow());

    {
        let (chat, state, notice, input) = (
            Rc::clone(&chat),
            Rc::clone(&state),
            notice.clone(),
            input.clone(),
        );
        app.on_message(move |_, update: &Update| match update {
            Update::Offline => {
                connection.set_text("● Reconnecting").fg(theme.warning);
            }
            Update::Failed { retry, error } => {
                notice.set_text(format!("Not sent. {error}")).visible(true);
                if let Some((_, task)) = retry
                    && input.value().is_empty()
                {
                    input.set_value(task);
                }
                state.borrow_mut().retry.clone_from(retry);
            }
            Update::Snapshot { following, run } => {
                if *following != target.load(Ordering::Relaxed) {
                    return;
                }
                connection.set_text("● Live").fg(theme.success);
                state.borrow_mut().run.clone_from(run);
                chat.render(&state.borrow());
            }
        });
    }

    app.on_key_capture(move |cx, key| {
        if key.matches("enter") {
            send(&input, &state, &commands, &workflow, &notice);
        } else if key.matches("ctrl+t") {
            let mut state = state.borrow_mut();
            state.updates_open = !state.updates_open;
            chat.render(&state);
        } else if key.matches("ctrl+o") {
            let mut state = state.borrow_mut();
            state.draft_open = !state.draft_open;
            chat.render(&state);
        } else if key.matches("up") {
            body.scroll_by(0.0, -1.0);
        } else if key.matches("down") {
            body.scroll_by(0.0, 1.0);
        } else if key.matches("pageup") {
            body.scroll_by(0.0, -10.0);
        } else if key.matches("pagedown") {
            body.scroll_by(0.0, 10.0);
        } else {
            return;
        }
        cx.stop_propagation();
    });
}

/// Turns the composer's text into one command. A reply to a pending approval answers the approval
/// the user was shown; anything else starts a new task.
fn send(
    input: &Input,
    state: &RefCell<State>,
    commands: &mpsc::SyncSender<Command>,
    workflow: &str,
    notice: &Text,
) {
    let value = input.value();
    let text = value.trim();
    if text.is_empty() {
        return;
    }
    let mut state = state.borrow_mut();
    let command = match (state.pending(), answer(text)) {
        (Some((id, approval)), Some(allow)) => Command::Decide {
            id,
            decision: Decision { approval, allow },
        },
        _ => Command::Start(Start {
            // Sending the same task again after a failure must not start it twice.
            request_id: state
                .retry
                .take()
                .filter(|(_, task)| task == text)
                .map_or_else(Uuid::new_v4, |(id, _)| id),
            task: text.to_owned(),
            workflow: workflow.to_owned(),
        }),
    };
    if commands.try_send(command).is_ok() {
        input.set_value("");
        notice.visible(false);
    } else {
        notice
            .set_text("Not sent. dux is still sending your earlier messages.")
            .visible(true);
    }
}

#[cfg(test)]
mod tests {
    use super::{Command, LATEST, Update, mount};
    use dux_protocol::{Run, RunId, Start, Status};
    use opentui::testing::TestApp;
    use std::sync::{Arc, atomic::AtomicI64, mpsc};
    use uuid::Uuid;

    fn chat(following: i64, queue: usize) -> (TestApp, mpsc::Receiver<Command>) {
        let app = TestApp::new(80, 30);
        let (commands, sent) = mpsc::sync_channel(queue);
        mount(
            &app,
            Arc::new(AtomicI64::new(following)),
            commands,
            "solo".into(),
        );
        (app, sent)
    }

    fn started(sent: &mpsc::Receiver<Command>) -> Option<Start> {
        match sent.try_recv() {
            Ok(Command::Start(start)) => Some(start),
            _ => None,
        }
    }

    fn show(app: &TestApp, update: Update) {
        app.proxy()
            .send(update)
            .expect("the UI should accept a message");
    }

    fn run(id: i64, status: Status) -> Update {
        Update::Snapshot {
            following: LATEST,
            run: Some(Arc::new(Run {
                id: RunId(id),
                task: "Keep progress".into(),
                history: vec!["Task accepted".into(), "Draft ready for approval".into()],
                workflow: "solo".into(),
                status,
                draft: "# Keep progress\n\n- [ ] Save".into(),
            })),
        }
    }

    #[test]
    fn a_reply_answers_the_approval_on_screen_and_the_chat_survives_a_disconnect() {
        let (app, sent) = chat(LATEST, 8);
        let approval = Uuid::new_v4();
        show(&app, run(7, Status::Drafted));
        let screen = app.text();
        assert!(screen.contains("#7  Keep progress"), "{screen}");
        assert!(screen.contains("dux is typing"), "{screen}");
        assert!(!screen.contains("Approve"), "{screen}");

        show(&app, run(7, Status::AwaitingApproval { approval }));
        let screen = app.text();
        assert!(screen.contains("Approve it?"), "{screen}");
        assert!(!screen.contains("dux is typing"), "{screen}");
        app.type_text("Yes");
        app.press("enter");
        let (id, decision) = match sent.try_recv() {
            Ok(Command::Decide { id, decision }) => Some((id, decision)),
            _ => None,
        }
        .expect("a reply to a pending approval must answer it");
        assert_eq!(
            (id, decision.approval, decision.allow),
            (RunId(7), approval, true)
        );

        show(&app, Update::Offline);
        let screen = app.text();
        assert!(screen.contains("Reconnecting"), "{screen}");
        assert!(screen.contains("Approve it?"), "{screen}");

        show(&app, run(7, Status::Approved));
        let screen = app.text();
        assert!(screen.contains("dux export 7"), "{screen}");
        assert!(screen.contains("Live"), "{screen}");
        assert!(!screen.contains("Approve it?"), "{screen}");
    }

    #[test]
    fn a_message_starts_a_task_and_a_failed_one_is_retried_under_the_same_request() {
        let (app, sent) = chat(LATEST, 8);
        show(
            &app,
            Update::Snapshot {
                following: LATEST,
                run: None,
            },
        );
        assert!(app.text().contains("What should we work on?"));
        app.press("enter");
        assert!(
            sent.try_recv().is_err(),
            "an empty message must not be sent"
        );

        app.type_text("  Fix login; Test it ");
        app.press("enter");
        let start = started(&sent).expect("the task must be sent");
        assert_eq!(
            (start.task.as_str(), start.workflow.as_str()),
            ("Fix login; Test it", "solo")
        );
        assert!(!app.text().contains("Fix login"), "{}", app.text());

        show(
            &app,
            Update::Failed {
                retry: Some((start.request_id, start.task)),
                error: "The dux server is stopped".into(),
            },
        );
        let screen = app.text();
        assert!(
            screen.contains("Not sent. The dux server is stopped"),
            "{screen}"
        );
        assert!(screen.contains("Fix login; Test it"), "{screen}");
        app.press("enter");
        let retry = started(&sent).expect("the retry must be sent");
        assert_eq!(retry.request_id, start.request_id);
        assert!(!app.text().contains("Not sent"), "{}", app.text());
    }

    #[test]
    fn a_full_queue_keeps_the_message_in_the_composer() {
        let (app, sent) = chat(LATEST, 1);
        for task in ["One", "Two"] {
            app.type_text(task);
            app.press("enter");
        }
        let screen = app.text();
        assert!(screen.contains("still sending"), "{screen}");
        assert!(screen.contains("Two"), "{screen}");
        assert!(sent.try_recv().is_ok());
        assert!(sent.try_recv().is_err());
    }

    #[test]
    fn updates_and_the_draft_open_on_request_and_other_runs_are_ignored() {
        let (app, _sent) = chat(LATEST, 8);
        show(
            &app,
            run(
                7,
                Status::AwaitingApproval {
                    approval: Uuid::new_v4(),
                },
            ),
        );
        let screen = app.text();
        assert!(screen.contains("2 updates"), "{screen}");
        assert!(screen.contains("3 lines"), "{screen}");
        assert!(!screen.contains("Task accepted"), "{screen}");
        assert!(!screen.contains("- [ ] Save"), "{screen}");
        app.press("ctrl+t");
        app.press("ctrl+o");
        let screen = app.text();
        assert!(screen.contains("Task accepted"), "{screen}");
        assert!(screen.contains("- [ ] Save"), "{screen}");

        show(
            &app,
            Update::Snapshot {
                following: 3,
                run: None,
            },
        );
        assert!(app.text().contains("#7  Keep progress"), "{}", app.text());
    }

    #[test]
    fn control_and_command_d_toggle_dev_tools_and_typing_leaves_them_closed() {
        let (app, _sent) = chat(LATEST, 8);
        let screen = app.text();
        assert!(screen.contains("Ctrl+D"), "{screen}");
        app.type_text("pd");
        assert!(app.debug_overlay().is_none());
        assert!(!app.text().contains("Dev Tools"));
        for _ in 0..2 {
            app.press("backspace");
        }
        assert_eq!(app.text(), screen);

        app.feed(b"\x04");
        let open = app.text();
        assert!(open.contains("Dev Tools"));
        assert!(open.contains("Performance"));
        assert!(open.contains("FPS:"));
        assert!(open.contains("dux"));
        app.feed(b"\x1b[100;5:2u\x1b[100;5:3u");
        assert!(app.debug_overlay().is_some());
        app.feed(b"\x1b[100;9u");
        assert!(app.debug_overlay().is_none());
        assert_eq!(app.text(), screen);

        app.press("cmd+d");
        assert!(app.debug_overlay().is_some());
        assert!(!app.is_quitting());
    }

    #[test]
    fn resizing_docks_tools_above_the_chat_then_closes_them_if_they_no_longer_fit() {
        let app = TestApp::new(80, 24);
        let (commands, _sent) = mpsc::sync_channel(8);
        mount(
            &app,
            Arc::new(AtomicI64::new(LATEST)),
            commands,
            "solo".into(),
        );
        app.press("ctrl+d");
        let wide = app.render();
        assert!(wide.row(0).contains("dux"));
        assert!(wide.row(0).contains("Dev Tools"));

        app.resize(42, 18);
        let compact = app.render();
        assert!(compact.row(0).contains("Dev Tools"));
        assert!(compact.row(12).contains("dux"), "{}", app.text());
        assert!(compact.row(17).contains("quit"));
        assert!(app.debug_overlay().is_some());

        app.resize(42, 17);
        assert!(app.debug_overlay().is_none());
        assert!(app.text().contains("Need 42 × 18"));
        app.resize(32, 24);
        app.press("ctrl+d");
        let small = app.text();
        assert!(!small.contains("Performance"));
        assert!(small.contains("Need 42 × 18"));
        assert!(small.contains("quit"));
        app.resize(80, 24);
        assert!(!app.text().contains("Need 42 × 18"));
        assert!(app.debug_overlay().is_none());
    }

    #[test]
    fn activity_follows_updates_even_while_closed_and_preserves_the_chat() {
        let (app, _sent) = chat(LATEST, 8);
        let none = || Update::Snapshot {
            following: LATEST,
            run: None,
        };
        show(&app, none());
        app.press("ctrl+d");
        app.press("right");
        assert!(app.debug_overlay().is_none());
        assert!(app.text().contains("Live · No runs"));
        app.advance(std::time::Duration::from_secs(2));
        show(&app, Update::Offline);
        assert!(app.text().contains("2.00s   Reconnecting"));
        app.press("esc");
        assert!(!app.text().contains("Latest updates"));
        assert!(!app.is_quitting());

        show(&app, run(7, Status::Drafted));
        app.press("ctrl+d");
        let screen = app.text();
        assert!(screen.contains("#7  Drafted"));
        assert!(screen.contains("2 updates"), "{screen}");
        app.press("left");
        assert!(app.debug_overlay().is_some());
        app.press("ctrl+d");
        assert!(!app.text().contains("Performance"));
        assert!(app.text().contains("Keep progress"));
    }

    #[test]
    fn activity_keeps_only_the_nine_latest_updates_newest_first() {
        let app = TestApp::new(42, 18);
        let (commands, _sent) = mpsc::sync_channel(8);
        mount(
            &app,
            Arc::new(AtomicI64::new(LATEST)),
            commands,
            "solo".into(),
        );
        app.press("ctrl+d");
        app.press("right");
        for _ in 0..10 {
            show(
                &app,
                Update::Snapshot {
                    following: LATEST,
                    run: None,
                },
            );
            app.advance(std::time::Duration::from_secs(1));
        }
        let screen = app.text();
        assert_eq!(screen.matches("Live · No runs").count(), 9, "{screen}");
        assert!(!screen.contains("0.00s"));
        assert!(
            screen.find("9.00s").expect("latest update")
                < screen.find("1.00s").expect("oldest retained update")
        );
        assert!(screen.contains("dux"));
    }
}
