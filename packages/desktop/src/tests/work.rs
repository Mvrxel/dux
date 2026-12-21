//! Following and steering the helpers of a task from the side panel.

use super::*;
use dux_protocol::{Activity, ActivityKind, Helper, Task, TaskState};
use session::TaskAction;

const HELPER: RunId = RunId(3);

fn helper(status: Status, revision: i64) -> Helper {
    Helper {
        run_id: HELPER,
        parent: Some(RunId(1)),
        goal: "Fix the cookie".into(),
        status,
        operation: Some("shell.exec · cargo test".into()),
        result: None,
        revision: Some(revision),
        started_at: Some(0),
    }
}

fn task(state: TaskState, helper: Helper) -> Task {
    Task {
        id: 5,
        revision: 4,
        origin: Uuid::new_v4(),
        goal: "Fix sign-in".into(),
        state,
        notify: Default::default(),
        topics: vec![],
        coordinator: Some(RunId(1)),
        workers: vec![helper.run_id],
        helpers: vec![helper],
        started_at: Some(0),
        remaining_turns: 3,
        workflow: None,
        steps: vec![],
        summary: None,
        events: vec![],
    }
}

fn window(task: Task, width: f32) -> (Runtime<State>, mpsc::Receiver<Command>) {
    let (mut state, queue) = connected();
    state.personal = true;
    state.page.tasks.push(task);
    let env = Env {
        system_dark: true,
        scale: 1.0,
    };
    let mut ui = Runtime::new(state, ui::view, (width, 760.0), env);
    ui.frame(0.0);
    (ui, queue)
}

fn says(ui: &Runtime<State>, words: &str) -> bool {
    ui.elements()
        .into_iter()
        .filter(|e| !e.exiting)
        .filter_map(|e| e.text)
        .any(|text| text == words)
}

fn report(revision: i64) -> Event {
    let entry = Entry {
        run: Run {
            id: HELPER,
            task: "Fix the cookie".into(),
            workflow: dux_protocol::workflow::AGENT.into(),
            status: Status::Generating,
            history: vec![],
            draft: String::new(),
            chat: Some(dux_protocol::Chat {
                model: "test".into(),
                skills: vec![],
                attempt_id: Uuid::nil(),
                messages: vec![dux_protocol::Message {
                    id: Uuid::nil(),
                    run_id: HELPER,
                    reply_to: None,
                    role: dux_protocol::Role::User,
                    text: "Fix the cookie\nKeep sessions alive.".into(),
                }],
                error: None,
                usage: None,
            }),
        },
        activity: ["fs.patch · session.rs", "shell.exec · cargo test"]
            .into_iter()
            .zip(1..)
            .map(|(text, id)| Activity {
                id,
                at: "2026-12-21T14:05:00.000Z".into(),
                kind: ActivityKind::Operation,
                actor: "Code".into(),
                text: text.into(),
            })
            .collect(),
    };
    Event::Inspected(
        Query::Run {
            id: HELPER,
            revision: Some(revision),
        },
        Ok(Inspection::Run(entry)),
    )
}

#[test]
fn a_wide_window_shows_helpers_until_the_user_closes_the_panel() {
    let running = || task(TaskState::Waiting, helper(Status::Generating, 7));
    let (mut ui, _) = window(running(), 1280.0);
    assert!(ui.find("helper-3").is_some());
    assert!(says(&ui, "0 of 1 done") && says(&ui, "Running cargo test"));
    ui.click("close-work");
    ui.frame(0.4);
    assert!(ui.find("work-panel").is_none());
    ui.update(|s, tx| {
        let mut page = s.page.clone();
        page.sequence += 1;
        s.receive(Event::Live(page), tx);
    });
    ui.frame(0.4);
    assert!(
        ui.find("work-panel").is_none(),
        "new work must not reopen it"
    );
    ui.click("work");
    ui.frame(0.4);
    assert!(ui.find("helper-3").is_some());

    let (ui, _) = window(running(), 390.0);
    assert!(ui.find("work-panel").is_none(), "the chat comes first");
}

#[test]
fn a_helper_opens_to_its_task_progress_and_controls() {
    let (mut ui, queue) = window(
        task(TaskState::Waiting, helper(Status::Generating, 7)),
        1280.0,
    );
    ui.click("helper-3");
    ui.update(|s, tx| {
        s.requested = Some(Query::Run {
            id: HELPER,
            revision: Some(7),
        });
        s.receive(report(7), tx);
    });
    ui.frame(0.1);
    assert!(says(&ui, "Keep sessions alive."));
    assert!(says(&ui, "Edited session.rs") && says(&ui, "Running cargo test"));
    assert!(!says(&ui, "session.rs"), "edited files stay folded");
    ui.click("toggle-files");
    ui.frame(0.1);
    assert!(says(&ui, "session.rs"));

    // The next report replaces this one without blanking the view.
    let (inspect, reads) = mpsc::sync_channel(1);
    ui.update(|s, _| {
        if let Some(session) = &mut s.session {
            session.inspect = inspect;
        }
        if let Some(helper) = s.page.tasks.iter_mut().flat_map(|t| &mut t.helpers).next() {
            helper.revision = Some(8);
        }
        s.inspect_panel();
    });
    ui.frame(0.1);
    assert!(matches!(
        reads.try_recv(),
        Ok((
            1,
            Query::Run {
                id: HELPER,
                revision: Some(8)
            }
        ))
    ));
    assert!(says(&ui, "Edited session.rs"));

    ui.update(|s, _| s.hint = TextEdit::new("Try Safari 18"));
    ui.frame(0.1);
    ui.click("send-hint");
    assert!(matches!(queue.try_recv(),
        Ok(Command::Steer(1, HELPER, text)) if text == "Try Safari 18"));
    ui.update(|s, tx| s.receive(Event::Done(Ok(None)), tx));
    ui.frame(0.1);
    ui.click(&format!("process-control-{}-false", Uuid::nil()));
    assert!(matches!(
        queue.try_recv(),
        Ok(Command::Cancel(1, HELPER, _))
    ));
}

#[test]
fn paused_work_waits_for_the_user_and_continues_at_its_current_revision() {
    let mut paused = task(TaskState::Blocked, helper(Status::Completed, 7));
    paused.summary = Some("Coordinator needs authorization".into());
    let (mut ui, queue) = window(paused, 1280.0);
    assert!(says(&ui, "Waiting for you"));
    ui.click("continue-5");
    assert!(matches!(
        queue.try_recv(),
        Ok(Command::Task(1, 5, 4, TaskAction::Resume))
    ));
}

#[test]
fn settings_choose_the_folder_and_whether_dux_asks() {
    use dux_protocol::Approvals;
    let (mut ui, queue) = window(
        task(TaskState::Completed, helper(Status::Completed, 7)),
        1280.0,
    );
    ui.click("folder");
    ui.update(|s, tx| {
        s.requested = Some(Query::Details);
        s.receive(
            Event::Inspected(
                Query::Details,
                Ok(Inspection::Details {
                    mode: Some(Approvals::Auto),
                    approvals: vec![],
                    projects: vec![],
                    topics: vec![],
                    routines: vec![],
                }),
            ),
            tx,
        );
        s.project_path = TextEdit::new("/srv/shop");
    });
    ui.frame(0.1);
    ui.click("attach-project");
    assert!(matches!(queue.try_recv(),
        Ok(Command::Folder(1, Some(path))) if path == std::path::Path::new("/srv/shop")));
    ui.update(|s, tx| s.receive(Event::ProjectChanged(Err("missing".into())), tx));
    ui.frame(0.1);
    assert_eq!(ui.state.project_path.text, "/srv/shop");
    ui.click("mode-ask");
    assert!(matches!(
        queue.try_recv(),
        Ok(Command::Approvals(Approvals::Ask))
    ));
    ui.update(|s, tx| {
        s.receive(Event::ProjectChanged(Err("offline".into())), tx);
    });
    ui.frame(0.1);
    assert!(says(
        &ui,
        "Routine work runs right away. A model checks other actions first, and dux asks you when it has a concern."
    ));
    ui.click("mode-full");
    assert!(matches!(
        queue.try_recv(),
        Ok(Command::Approvals(Approvals::Full))
    ));
}
