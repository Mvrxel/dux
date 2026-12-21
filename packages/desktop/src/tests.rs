mod folders;
mod guide;
mod replies;
mod work;

use super::*;
use dux_protocol::{Entry, Run, Space, Status};
use rune::{Env, Runtime};
use std::sync::mpsc;

fn page(id: i64) -> SpaceSnapshot {
    SpaceSnapshot {
        sequence: 0,
        messages: vec![],
        tasks: vec![],
        space: Space {
            id,
            name: format!("space-{id}"),
        },
        names: vec!["space-1".into(), "space-2".into()],
        spaces: vec![],
        entries: vec![],
        focus: None,
        previous: None,
        next: None,
        folder: None,
        needs_you: vec![],
    }
}

fn connected() -> (State, mpsc::Receiver<Command>) {
    let (commands, queue) = mpsc::sync_channel(2);
    let mut state = State::new(PathBuf::new(), page(1));
    state.session = Some(Session {
        commands,
        models: mpsc::sync_channel(1).0,
        inspect: mpsc::sync_channel(1).0,
        folders: mpsc::sync_channel(1).0,
        events: mpsc::sync_channel(1).1,
    });
    (state, queue)
}

#[test]
fn retry_keeps_the_draft_and_reuses_the_request_for_the_same_message() {
    let (mut state, queue) = connected();
    let mut tx = Tx::default();
    state.input = TextEdit::new("Check the build");
    state.send(&mut tx);
    state.send(&mut tx);
    let (first, request) = queue
        .try_recv()
        .ok()
        .and_then(|command| match command {
            Command::Send(message, request) => Some((message, request)),
            _ => None,
        })
        .expect("the first send must queue a message");
    assert!(queue.try_recv().is_err());
    state.receive(Event::Done(Err("response lost".into())), &mut tx);
    assert_eq!(state.input.text, first.text);
    state.send(&mut tx);
    assert!(
        matches!(queue.try_recv(), Ok(Command::Send(message, id)) if id == request && message == first)
    );
    state.receive(Event::Done(Ok(None)), &mut tx);
    assert!(state.input.text.is_empty());
    state.input = TextEdit::new(&first.text);
    state.send(&mut tx);
    assert!(matches!(queue.try_recv(), Ok(Command::Send(_, id)) if id != request));
}

#[test]
fn browsing_history_ignores_late_snapshots_from_the_live_conversation() {
    let (mut state, queue) = connected();
    let mut tx = Tx::default();
    let mut earlier = page(1);
    earlier.focus = Some(RunId(7));
    state.post(Command::Browse(1, earlier.focus));
    assert!(matches!(
        queue.try_recv(),
        Ok(Command::Browse(1, Some(RunId(7))))
    ));
    state.receive(Event::Done(Ok(Some(earlier))), &mut tx);
    state.receive(Event::Live(page(1)), &mut tx);
    assert_eq!(state.page.focus, Some(RunId(7)));
    state.send(&mut tx);
    assert!(queue.try_recv().is_err());
}

fn review(approval: Uuid) -> (Runtime<State>, mpsc::Receiver<Command>) {
    let (mut state, queue) = connected();
    state.page.entries.push(Entry {
        run: Run {
            id: RunId(7),
            task: "Check retries".into(),
            workflow: "reviewed".into(),
            status: Status::AwaitingApproval { approval },
            history: vec![],
            draft: "# Check retries".into(),
            chat: None,
        },
        activity: vec![],
    });
    let env = Env {
        system_dark: true,
        scale: 1.0,
    };
    let mut ui = Runtime::new(state, ui::view, (390.0, 620.0), env);
    ui.frame(0.0);
    (ui, queue)
}

#[test]
fn clicking_approve_sends_the_displayed_revision_and_run() {
    let approval = Uuid::new_v4();
    let (mut ui, queue) = review(approval);
    let (x, y) = ui
        .find(&format!("approve-7-{approval}"))
        .expect("approval should be reachable in a narrow window");
    ui.pointer_down(x, y);
    ui.pointer_up(x, y);
    ui.frame(0.02);
    assert!(
        matches!(queue.try_recv(), Ok(Command::Decide(RunId(7), d)) if d.approval == approval && d.allow)
    );
}

#[test]
fn a_press_in_progress_cannot_approve_a_replacement_draft() {
    let approval = Uuid::new_v4();
    let (mut ui, queue) = review(approval);
    let (x, y) = ui
        .find(&format!("approve-7-{approval}"))
        .expect("the original decision should be visible");
    ui.pointer_down(x, y);
    ui.frame(0.02);
    ui.update(|s, _| {
        let run = &mut s
            .page
            .entries
            .first_mut()
            .expect("the displayed run must exist")
            .run;
        run.status = Status::AwaitingApproval {
            approval: Uuid::new_v4(),
        };
        run.draft = "# Different instructions".into();
    });
    ui.frame(0.02);
    ui.pointer_up(x, y);
    ui.frame(0.02);
    assert!(!matches!(queue.try_recv(), Ok(Command::Decide(_, d)) if d.approval != approval));
}

#[test]
fn returning_to_latest_cannot_turn_a_reply_into_an_independent_task() {
    let (mut state, queue) = connected();
    state.page.focus = Some(RunId(7));
    state.reply = Some(Reply::Steer(RunId(7)));
    state.input = TextEdit::new("Keep the reply attached");
    state.post(Command::Browse(1, None));
    assert!(queue.try_recv().is_err());
    assert!(state.error.is_some());
    state.send(&mut Tx::default());
    assert!(matches!(queue.try_recv(), Ok(Command::Send(message, _))
        if message.target == Some(RunId(7)) && message.text == "Keep the reply attached"));
}

#[test]
fn picking_a_server_model_uses_its_slug_and_keeps_the_draft() {
    let (mut ui, queue) = review(Uuid::new_v4());
    ui.update(|s, _| s.input = TextEdit::new("Check the output"));
    ui.frame(0.02);
    ui.click("details");
    ui.frame(0.4);
    ui.click("model");
    ui.update(|s, tx| {
        s.receive(
            Event::Models(Ok(vec![dux_protocol::Model {
                slug: "test-model".into(),
                display_name: "Test model".into(),
            }])),
            tx,
        );
    });
    ui.frame(0.02);
    ui.click("model-test-model");
    ui.frame(0.02);
    assert!(ui.find("models").is_none());
    assert!(queue.try_recv().is_err());
    ui.click("send");
    assert!(matches!(queue.try_recv(), Ok(Command::Send(message, _))
        if message.model.as_deref() == Some("test-model") && message.text == "Check the output"));
}

#[test]
fn slash_commands_do_not_fall_through_to_tasks() {
    let (mut s, queue) = connected();
    let mut tx = Tx::default();
    for invalid in ["/focus xyz", "/focus -1", "/model a b", "/unknown"] {
        s.input = TextEdit::new(invalid);
        s.send(&mut tx);
        assert!(s.error.is_some());
        assert_eq!(s.input.text, invalid);
        assert!(queue.try_recv().is_err());
    }
    for command in ["/model test-model", "/model off"] {
        s.input = TextEdit::new(command);
        s.send(&mut tx);
        assert!(s.input.text.is_empty());
        assert!(queue.try_recv().is_err());
    }
    s.input = TextEdit::new("//etc/hosts");
    s.send(&mut tx);
    assert!(matches!(queue.try_recv(), Ok(Command::Send(message, _))
        if message.model.is_none() && message.text == "/etc/hosts"));
}

#[test]
fn opening_work_from_the_command_menu_keeps_a_targeted_draft() {
    let (mut ui, queue) = review(Uuid::new_v4());
    ui.click("reply-7");
    ui.update(|s, _| s.input = TextEdit::new("Add a test"));
    ui.frame(0.02);
    ui.click("commands");
    ui.frame(0.02);
    assert!(ui.find("command-model").is_none());
    assert!(ui.find("command-focus").is_none());
    ui.click("command-work");
    ui.frame(0.02);
    assert!(ui.find("work-panel").is_some());
    ui.update(|s, tx| {
        s.close_work();
        s.send(tx);
    });
    assert!(matches!(queue.try_recv(), Ok(Command::Send(message, _))
        if message.target == Some(RunId(7)) && message.text == "Add a test"));
}

fn published(id: Uuid, sequence: i64) -> SpaceSnapshot {
    let mut snapshot = page(1);
    snapshot.sequence = sequence;
    let message = dux_protocol::Message {
        id,
        run_id: RunId(9),
        role: dux_protocol::Role::Assistant,
        reply_to: None,
        text: "Safari passed too.".into(),
    };
    snapshot.messages.push(dux_protocol::ChatPart {
        group_id: id,
        task_ids: vec![],
        topic_ids: vec![],
        quote: None,
        message: message.clone(),
    });
    snapshot.entries.push(Entry {
        run: Run {
            id: message.run_id,
            workflow: dux_protocol::workflow::CHAT.into(),
            status: Status::Completed,
            task: "Check login".into(),
            history: vec![],
            draft: String::new(),
            chat: Some(dux_protocol::Chat {
                model: "test-model".into(),
                skills: vec![],
                attempt_id: Uuid::new_v4(),
                messages: vec![message],
                error: None,
                usage: None,
            }),
        },
        activity: vec![],
    });
    snapshot
}

#[test]
fn quoted_reply_keeps_its_anchor_and_draft_context_across_updates_and_retry() {
    let (mut state, queue) = connected();
    let seen = Uuid::new_v4();
    state.page = published(seen, 11);
    state.model = Some("test-model".into());
    let mut ui = Runtime::new(
        state,
        ui::view,
        (780.0, 620.0),
        Env {
            system_dark: true,
            scale: 1.0,
        },
    );
    ui.frame(0.0);
    ui.click(&format!("quote-{seen}"));
    ui.update(|s, tx| {
        s.input = TextEdit::new("Which version?");
        s.edited(tx);
        s.receive(Event::Live(published(Uuid::new_v4(), 12)), tx);
        s.send(tx);
    });
    let (message, key) = next_send(&queue);
    assert_eq!(message.target, None);
    assert_eq!(message.reply_to, Some(seen));
    assert_eq!(
        message.attention,
        Some(Attention {
            message_id: Some(seen),
            seen_through: 11
        })
    );
    ui.update(|s, tx| {
        s.receive(Event::Done(Err("connection lost".into())), tx);
        s.receive(Event::Live(published(Uuid::new_v4(), 15)), tx);
        s.send(tx);
    });
    assert_eq!(next_send(&queue), (message, key));
    ui.update(|s, tx| {
        s.receive(Event::Done(Ok(None)), tx);
        s.input = TextEdit::new("One more thing");
        s.send(tx);
    });
    let (fresh, _) = next_send(&queue);
    assert_eq!(fresh.reply_to, None);
    assert_eq!(
        fresh
            .attention
            .expect("new draft must capture context")
            .seen_through,
        15
    );
}

fn next_send(queue: &mpsc::Receiver<Command>) -> (Message, Uuid) {
    queue
        .try_recv()
        .ok()
        .and_then(|command| match command {
            Command::Send(message, request) => Some((message, request)),
            _ => None,
        })
        .expect("a single message should have been queued")
}

#[test]
fn quoting_in_local_mode_requires_a_model_and_keeps_the_draft() {
    let (mut state, queue) = connected();
    let mut tx = Tx::default();
    let target = Uuid::new_v4();
    state.page = published(target, 7);
    state.reply = Some(Reply::Quote(target, "Safari passed too.".into()));
    state.input = TextEdit::new("Which browser?");
    state.send(&mut tx);
    assert!(matches!(state.menu, Some(Menu::Models)));
    assert!(queue.try_recv().is_err());
    state.choose_model(Some("test-model".into()), &mut tx);
    state.send(&mut tx);
    let (message, _) = next_send(&queue);
    assert_eq!(message.text, "Which browser?");
    assert_eq!(message.reply_to, Some(target));
}

#[test]
fn stale_inspector_data_cannot_replace_the_open_panel() {
    let (mut state, _) = connected();
    state.requested = Some(Query::Details);
    let old = Query::Task { id: 1, revision: 3 };
    state.receive(
        Event::Inspected(old, Err("stale".into())),
        &mut Tx::default(),
    );
    assert!(state.inspection.is_none());
}

#[test]
fn desktop_follows_live_system_changes_unless_overridden() {
    fn background(ui: &mut Runtime<State>) -> rune::Color {
        for _ in 0..30 {
            ui.frame(1.0 / 60.0);
        }
        ui.elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some("desktop"))
            .expect("the desktop must paint the window background")
            .fill
    }

    let (state, _) = connected();
    let mut ui = Runtime::new(
        state,
        ui::view,
        (780.0, 560.0),
        Env {
            system_dark: false,
            scale: 1.0,
        },
    );
    let light = background(&mut ui);
    assert_eq!(light, rune::Color::srgb(0xf0f0ef));
    ui.set_system_dark(true);
    let dark = background(&mut ui);
    assert_eq!(dark, rune::Color::srgb(0x0c0c0c));
    ui.update(|s, _| s.scheme = ColorScheme::Light);
    assert_eq!(background(&mut ui), light);
    ui.set_system_dark(false);
    ui.update(|s, _| s.scheme = ColorScheme::Dark);
    assert_eq!(background(&mut ui), dark);
    ui.update(|s, _| s.scheme = ColorScheme::System);
    assert_eq!(background(&mut ui), light);
}

#[test]
fn theme_preferences_are_local_and_invalid_preferences_are_reported() {
    let dir = env::temp_dir().join(format!("dux-test-{}", Uuid::new_v4()));
    std::fs::create_dir(&dir).expect("private theme profile");
    assert_eq!(
        appearance::load(&dir).expect("new desktop profile"),
        ColorScheme::System
    );
    let mut state = State::new(dir.clone(), page(1));
    for scheme in [ColorScheme::Light, ColorScheme::Dark, ColorScheme::System] {
        state.choose_theme(scheme, &mut Tx::default());
        assert!(state.theme_error.is_none());
        assert_eq!(
            appearance::load(&dir).expect("reopen the theme preference"),
            scheme
        );
    }
    std::fs::write(dir.join("desktop-theme"), "unexpected").expect("invalid preference fixture");
    assert_eq!(
        appearance::load(&dir)
            .expect_err("invalid themes must be reported")
            .kind(),
        std::io::ErrorKind::InvalidData
    );
    std::fs::remove_dir_all(&dir).expect("remove the test profile");
    state.choose_theme(ColorScheme::Dark, &mut Tx::default());
    assert!(state.theme_error.is_some());
    assert_eq!(state.scheme, ColorScheme::Dark);
}

#[test]
fn draft_focus_tracks_the_visible_conversation_when_an_older_run_replies_last() {
    use dux_client::chat::DraftFocus;
    let current_id = Uuid::new_v4();
    let older_id = Uuid::new_v4();
    let mut snapshot = published(current_id, 12);
    let mut older = published(older_id, 11);
    let mut entry = older.entries.pop().expect("older chat");
    let mut part = older.messages.pop().expect("older reply");
    entry.run.id = RunId(8);
    part.message.run_id = entry.run.id;
    entry.run.chat.as_mut().expect("older chat").messages = vec![part.message.clone()];
    snapshot.entries.insert(0, entry);
    snapshot.messages.push(part);

    let mut attention = None;
    DraftFocus::VisibleRuns.update(&mut attention, Some(&snapshot), false);
    assert_eq!(
        attention,
        Some(Attention {
            message_id: Some(older_id),
            seen_through: 12
        })
    );
    assert_eq!(
        DraftFocus::CurrentChat.message_id(&snapshot),
        Some(current_id)
    );
    snapshot.sequence += 1;
    snapshot.messages.pop().expect("remove the older reply");
    DraftFocus::VisibleRuns.update(&mut attention, Some(&snapshot), false);
    assert_eq!(
        attention,
        Some(Attention {
            message_id: Some(older_id),
            seen_through: 12
        })
    );
    DraftFocus::VisibleRuns.update(&mut attention, Some(&snapshot), true);
    assert_eq!(attention, None);
}

#[test]
fn personal_approval_uses_the_action_on_screen_and_an_explicit_click() {
    let approval = Uuid::new_v4();
    let (mut ui, queue) = review(approval);
    ui.update(|s, _| {
        s.personal = true;
        let run = &mut s.page.entries.first_mut().expect("pending action").run;
        run.workflow = "chat".into();
        run.draft = "Read notes.txt".into();
        run.chat = Some(dux_protocol::Chat {
            attempt_id: Uuid::new_v4(),
            model: "test".into(),
            skills: vec![],
            messages: vec![],
            error: None,
            usage: None,
        });
    });
    ui.frame(0.1);
    assert!(ui.find("draft-7").is_some());
    ui.click(&format!("allow-once-7-{approval}"));
    assert!(
        matches!(queue.try_recv(),Ok(Command::Decide(RunId(7),choice)) if choice.approval==approval && choice.allow)
    );
}

#[test]
fn receiving_a_receipt_does_not_clear_new_typing() {
    let (mut state, _queue) = connected();
    state.personal = true;
    let mut tx = Tx::default();
    state.input = TextEdit::new("Compare quotes");
    state.send(&mut tx);
    state.input = TextEdit::new("And check the tax");
    state.receive(Event::Done(Ok(None)), &mut tx);
    assert_eq!(state.input.text, "And check the tax");
}
