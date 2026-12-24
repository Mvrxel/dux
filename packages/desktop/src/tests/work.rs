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
        lead: None,
        started_at: Some(0),
        remaining_turns: 3,
        workflow: None,
        steps: vec![],
        waits: vec![],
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
        activity: ["fs.edit · session.rs", "shell.exec · cargo test"]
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
        Ok(Inspection::Run(Box::new(entry))),
    )
}

#[test]
fn web_preview_keeps_the_draft_and_rejects_non_web_addresses() {
    let (mut ui, queue) = window(
        task(TaskState::Waiting, helper(Status::Generating, 7)),
        1280.0,
    );
    ui.update(|s, _| s.input = TextEdit::new("Keep this reply"));
    ui.click("open-preview");
    ui.frame(0.4);
    assert!(ui.find("preview-url").is_some());
    ui.click("preview-phone");
    ui.update(|s, _| s.preview.address = TextEdit::new("file:///tmp/example"));
    ui.frame(0.4);
    ui.click("preview-go");
    ui.frame(0.4);
    assert!(says(&ui, "Only HTTP and HTTPS pages can be previewed."));
    assert!(says(&ui, "390 × 844"));
    ui.click("close-work");
    ui.frame(0.4);
    assert!(ui.find("work-panel").is_none());
    ui.update(|s, _| assert_eq!(s.input.text, "Keep this reply"));
    assert!(queue.try_recv().is_err());
}

#[test]
fn expanding_work_borrows_space_from_navigation_and_preserves_the_draft() {
    let running = || task(TaskState::Waiting, helper(Status::Generating, 7));
    let (mut ui, _) = window(running(), 1120.0);
    ui.update(|s, _| s.input = TextEdit::new("Please also check Safari"));
    ui.frame(0.4);
    let panel = ui.find("work-panel").expect("docked work").0;
    ui.click("expand-work");
    ui.frame(0.4);
    assert!(ui.find("personal-spaces").is_none());
    assert!(ui.find("work-panel").expect("expanded work").0 < panel);
    assert!(ui.find("composer").is_some() && ui.find("switch-space").is_some());
    ui.click("expand-work");
    ui.frame(0.4);
    assert!(ui.find("personal-spaces").is_some());
    ui.click("toggle-spaces");
    ui.frame(0.4);
    assert!(ui.find("personal-spaces").is_none());
    ui.click("toggle-spaces");
    ui.frame(0.4);
    assert!(ui.find("personal-spaces").is_some());
    assert_eq!(ui.state.input.text, "Please also check Safari");

    let (mut narrow, _) = window(running(), 390.0);
    narrow.click("work");
    narrow.frame(0.4);
    assert!(narrow.find("close-work").is_some() && narrow.find("expand-work").is_none());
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
    assert!(says(&ui, "Needs you"));
    ui.click("continue-5");
    assert!(matches!(
        queue.try_recv(),
        Ok(Command::Task(1, 5, 4, TaskAction::Resume))
    ));
}

#[test]
fn settings_lead_to_the_folder_window_and_choose_whether_dux_asks() {
    use dux_protocol::Approvals;
    let (mut ui, queue) = window(
        task(TaskState::Completed, helper(Status::Completed, 7)),
        1280.0,
    );
    ui.update(|s, tx| {
        s.open_work(Work::Details);
        s.requested = Some(Query::Details);
        s.receive(
            Event::Inspected(
                Query::Details,
                Ok(Inspection::Details {
                    mode: Some(Approvals::Auto),
                    approvals: vec![],
                    projects: vec![],
                    topics: vec![],
                }),
            ),
            tx,
        );
    });
    ui.frame(0.1);
    ui.click("choose-folder");
    ui.frame(0.4);
    assert!(ui.find("folder-browser").is_some());
    ui.click("close-folders");
    ui.frame(0.4);
    assert!(ui.find("folder-browser").is_none());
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

fn step(id: &str, needs: &[&str], state: &str, run: Option<RunId>) -> dux_protocol::StepStatus {
    dux_protocol::StepStatus {
        id: id.into(),
        state: state.into(),
        run_id: run,
        needs: needs.iter().map(|n| (*n).to_owned()).collect(),
    }
}

#[test]
fn a_workflow_shows_its_steps_in_order_and_opens_the_one_that_runs() {
    let mut work = task(TaskState::Waiting, helper(Status::Generating, 7));
    work.goal = "Run release-checks@2".into();
    work.workflow = Some("release-checks@2".into());
    work.steps = vec![
        step("summary", &["unit-tests", "safari"], "pending", None),
        step("build", &[], "completed", None),
        step("unit-tests", &["build"], "completed", None),
        step("safari", &["build"], "running", Some(HELPER)),
    ];
    let (mut ui, _) = window(work, 1280.0);
    assert!(says(&ui, "Release checks") && says(&ui, "Safari is running"));
    assert!(
        ui.find("helper-3").is_none(),
        "the bar stands for the steps"
    );
    ui.click("task-open-5");
    ui.frame(0.4);
    assert!(says(&ui, "Running cargo test"));
    assert!(says(&ui, "Starts after Unit tests and Safari"));
    let top = |key: &str| ui.find(key).expect("step").1;
    assert!(top("step-build") < top("step-safari"));
    assert_eq!(top("step-unit-tests"), top("step-safari"));
    assert!(top("step-safari") < top("step-summary"));
    ui.click("step-safari");
    ui.frame(0.4);
    assert!(ui.find("events-3").is_some() || says(&ui, "Loading…"));
}

#[test]
fn the_strip_replaces_a_closed_panel_and_never_repeats_an_open_one() {
    let (mut ui, _) = window(task(TaskState::Blocked, helper(Status::Failed, 7)), 1280.0);
    assert!(ui.find("work-strip").is_none());
    ui.click("close-work");
    ui.frame(0.4);
    assert!(ui.find("work-strip").is_some());
    ui.click("strip-5");
    ui.frame(0.4);
    assert!(ui.find("work-strip").is_none());
    assert!(ui.find("task-activity-5").is_some());
}

#[test]
fn an_unknown_kind_of_automation_is_shown_without_changes_here() {
    use dux_protocol::automation::{Automations, Item, Outcome, Section};
    let found = Automations {
        sections: vec![Section {
            key: "dreams".into(),
            title: "While you sleep".into(),
            items: vec![Item {
                key: "one".into(),
                title: "Tidy up".into(),
                detail: "Every night".into(),
                last: Some(Outcome::Passed),
                at: Some(0),
                task: None,
            }],
        }],
    };
    let (mut ui, queue) = window(task(TaskState::Waiting, helper(Status::Queued, 7)), 1280.0);
    ui.click("tab-automations");
    ui.update(|s, tx| {
        let query = Query::Automations { revision: 4 };
        s.requested = Some(query);
        s.receive(
            Event::Inspected(query, Ok(Inspection::Automations(found))),
            tx,
        );
    });
    ui.frame(0.4);
    assert!(says(&ui, "While you sleep") && says(&ui, "Tidy up"));
    ui.click("ask-automation");
    assert!(
        queue.try_recv().is_err(),
        "asking starts with the user's own words"
    );
}

#[test]
fn work_that_waits_in_another_space_opens_there() {
    let (mut state, queue) = connected();
    let item = dux_protocol::NeedsYou {
        space: Space {
            id: 2,
            name: "Website".into(),
        },
        title: "Deploy".into(),
        detail: "Which server?".into(),
        task: Some(9),
        run: None,
    };
    state.attend(&item);
    assert!(matches!(queue.try_recv(), Ok(Command::Browse(2, None))));
    state.receive(Event::Done(Ok(Some(page(2)))), &mut Tx::default());
    assert!(state.work == Some(Work::Task(9)));
}

#[test]
fn the_note_about_work_shows_once_after_the_guide() {
    use crate::guide::Progress;
    let home = env::temp_dir().join(format!("dux-test-{}", Uuid::new_v4()));
    std::fs::create_dir(&home).expect("private profile");
    let (mut ui, _queue) = window(
        task(TaskState::Active, helper(Status::Generating, 1)),
        1120.0,
    );
    assert!(
        ui.find("got-it").is_none(),
        "someone who knows dux is left alone"
    );
    ui.update(|s, _| {
        s.home = home.clone();
        s.progress = Progress::Started;
    });
    ui.frame(0.4);
    ui.click("got-it");
    ui.frame(0.8);
    assert!(ui.find("first-work").is_none());
    assert_eq!(Progress::load(&home).expect("saved"), Progress::Done);
    std::fs::remove_dir_all(&home).expect("remove the test profile");
}

#[test]
fn pull_request_filters_and_description_use_the_same_snapshot() {
    use dux_protocol::pull_request::{Check, PullRequest, Status as Outcome, View};
    let (mut ui, _) = window(
        task(TaskState::Waiting, helper(Status::Generating, 7)),
        1280.0,
    );
    let (inspect, reads) = mpsc::sync_channel(1);
    ui.update(|s, _| s.session.as_mut().expect("connected").inspect = inspect);
    ui.click("open-pull-request");
    ui.update(|s, _| s.inspect_panel());
    let (_, query) = reads.try_recv().expect("opening reads the branch");
    let pr = PullRequest {
        repository: "example/app".into(),
        number: 42,
        title: "Find folders".into(),
        description: "Search full paths".into(),
        state: "OPEN".into(),
        branch: "feature".into(),
        base: "main".into(),
        author: None,
        files: 3,
        additions: 4,
        deletions: 1,
        checks: vec![
            Check {
                name: "Smoke".into(),
                status: Outcome::Failed,
                url: None,
            },
            Check {
                name: "Lint".into(),
                status: Outcome::Passed,
                url: None,
            },
        ],
        more_checks: false,
    };
    ui.update(|s, tx| {
        s.receive(
            Event::Inspected(
                query,
                Ok(Inspection::PullRequest(View::Found(Box::new(pr)))),
            ),
            tx,
        )
    });
    ui.frame(0.4);
    assert!(says(&ui, "Smoke") && says(&ui, "Lint"));
    ui.click("pr-filter-Failed");
    ui.frame(0.4);
    assert!(says(&ui, "Smoke") && !says(&ui, "Lint"));
    ui.click("pr-description");
    ui.frame(0.4);
    assert!(says(&ui, "Search full paths"));
    ui.update(|s, _| s.inspect_panel());
    assert!(reads.try_recv().is_err());
    ui.click("refresh-pull-request");
    ui.update(|s, tx| {
        s.inspect_panel();
        s.receive(Event::Inspected(query, Err("stale".into())), tx);
        assert!(s.inspection.is_none());
    });
    assert!(matches!(
        reads.try_recv(),
        Ok((_, Query::PullRequest { .. }))
    ));
}

#[test]
fn files_follow_the_space_and_preserve_the_composer() {
    use dux_protocol::files::{Change, Document, Files, Kind, Line};
    let (mut ui, _) = window(
        task(TaskState::Waiting, helper(Status::Generating, 1)),
        1280.0,
    );
    let (inspect, reads) = mpsc::sync_channel(1);
    ui.update(|s, _| {
        s.page.folder = Some("/project".into());
        s.input = TextEdit::new("Keep this");
        s.session.as_mut().expect("session").inspect = inspect;
    });
    ui.click("work-files");
    ui.update(|s, _| s.inspect_panel());
    let (space, query) = reads.try_recv().expect("read files on open");
    assert_eq!(space, 1);
    ui.update(|s, tx| {
        s.receive(
            Event::Inspected(
                query,
                Ok(Inspection::Files(Files {
                    repository: true,
                    partial: false,
                    changes: vec![Change {
                        path: "src/main.rs".into(),
                        kind: Kind::Modified,
                        added: 1,
                        removed: 0,
                        binary: false,
                        partial: false,
                        lines: vec![Line {
                            old: None,
                            new: Some(3),
                            text: "new line".into(),
                        }],
                    }],
                    documents: vec![Document {
                        path: "README.md".into(),
                        text: "# Notes".into(),
                        partial: false,
                    }],
                })),
            ),
            tx,
        )
    });
    ui.frame(0.4);
    assert!(says(&ui, "new line"));
    ui.click("file-src/main.rs");
    ui.frame(0.4);
    assert!(!says(&ui, "new line"));
    ui.click("files-documents");
    ui.frame(0.4);
    assert!(ui.find("read-README.md").is_some());
    ui.click("document-mode");
    ui.frame(0.4);
    assert!(says(&ui, "# Notes"));
    ui.click("files-refresh");
    ui.update(|s, _| s.inspect_panel());
    assert!(matches!(
        reads.try_recv(),
        Ok((1, Query::Files { refresh: 2, .. }))
    ));
    ui.click("work-back");
    ui.frame(0.4);
    assert!(ui.find("work-files").is_some());
    assert_eq!(ui.state.input.text, "Keep this");
}
