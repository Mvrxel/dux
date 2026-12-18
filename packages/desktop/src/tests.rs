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
        entries: vec![],
        focus: None,
        previous: None,
        next: None,
    }
}

fn connected() -> (State, mpsc::Receiver<Command>) {
    let (commands, queue) = mpsc::sync_channel(2);
    let mut state = State::new(PathBuf::new(), PathBuf::from("atlas"), page(1));
    state.session = Some(Session {
        commands,
        models: mpsc::sync_channel(1).0,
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
    state.steer = Some(RunId(7));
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
