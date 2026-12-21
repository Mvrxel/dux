use super::*;
use crate::engine::chat::{Generation, Progress};
use dux_protocol::{Definition, PersonalSpace, SaveWorkflow, TaskState};
use jiff::Timestamp;

fn conversation(engine: &mut Engine) -> i64 {
    let space = engine
        .personal_space(PersonalSpace {
            request_id: Uuid::new_v4(),
            name: "Shop".into(),
        })
        .expect("space")
        .id;
    engine
        .set_folder(space, Some("/shop".into()))
        .expect("folder");
    space
}

fn engine() -> (Engine, i64) {
    let mut engine = Engine::open(Connection::open_in_memory().expect("database")).expect("engine");
    let space = conversation(&mut engine);
    (engine, space)
}

fn workflow(engine: &mut Engine, space: i64, name: &str) -> String {
    let definition: Definition = serde_json::from_value(json!({
        "schemaVersion": 1, "name": name, "steps": [
            {"id": "build", "agent": {"task": "Build it"}},
            {"id": "safari", "needs": ["build"], "agent": {"task": "Check Safari"}}
        ]
    }))
    .expect("definition");
    engine
        .save_workflow(
            space,
            SaveWorkflow {
                request_id: Uuid::new_v4(),
                definition,
            },
        )
        .expect("save")
}

fn schedule(engine: &mut Engine, space: i64, workflow: String, notify: Notify) -> i64 {
    engine
        .schedule(
            space,
            Schedule {
                request_id: Uuid::new_v4(),
                script: None,
                workflow: Some(workflow),
                cron: "0 2 * * *".into(),
                timezone: "UTC".into(),
                notify,
                input: json!({}),
            },
        )
        .expect("schedule")
        .next_at
}

fn at(second: i64) -> Timestamp {
    Timestamp::from_second(second).expect("timestamp")
}

fn finish(engine: &mut Engine, job: &Generation, text: &str) {
    engine
        .progress(job.id, job.attempt, Progress::Text(text.into()))
        .expect("text");
    engine
        .progress(job.id, job.attempt, Progress::Completed(None))
        .expect("finish");
}

/// The message that started a responder.
fn said(job: &Generation) -> &str {
    &job.current.last().expect("message").text
}

fn next(engine: &mut Engine) -> Generation {
    engine.ready().expect("ready").expect("work to do")
}

fn trigger(engine: &mut Engine, space: i64, event: &str, outcome: Option<&str>, workflow: String) {
    engine
        .add_trigger(
            Scope {
                space,
                run: RunId(0),
                attempt: Uuid::nil(),
            },
            Trigger {
                event: event.into(),
                outcome: outcome.map(Into::into),
                workflow,
                task: None,
            },
        )
        .expect("trigger");
}

fn webhook(engine: &mut Engine, space: i64, id: &str, status: &str) {
    let report = serde_json::from_value(
        json!({"repository":"shop","revision":"abc","build":"42","status":status}),
    )
    .expect("report");
    engine.report("ci", space, id, report).expect("receive");
}

#[test]
fn a_scheduled_workflow_runs_in_its_folder_once_and_stays_out_of_the_conversation() {
    let (mut e, space) = engine();
    let checks = workflow(&mut e, space, "release-checks");
    let due = schedule(&mut e, space, checks, Notify::Always);
    assert!(e.due(at(due)).expect("tick").is_none());
    assert!(e.due(at(due)).expect("repeated tick").is_none());
    let build = next(&mut e);
    assert_eq!(build.directory.as_deref(), Some("/shop".as_ref()));
    assert!(e.ready().expect("one step at a time").is_none());

    // Nobody wrote the request, so a safety check must not read it as the user's permission.
    let scope = Scope {
        space,
        run: build.id,
        attempt: build.attempt,
    };
    assert!(e.background(scope).expect("background").said.is_empty());

    // Moving the Space leaves work in progress where it began, and a schedule never overlaps itself.
    e.set_folder(space, Some("/later".into())).expect("move");
    assert!(e.due(at(due + 86_400)).expect("next day").is_none());
    finish(&mut e, &build, "Built");
    let safari = next(&mut e);
    assert_eq!(safari.directory.as_deref(), Some("/shop".as_ref()));
    assert_eq!(e.tasks(space).expect("tasks").len(), 1);
    let steps = &e.tasks(space).expect("tasks").remove(0).steps;
    assert_eq!(steps.last().expect("step").needs, ["build"]);
    assert!(e.space(space, None).expect("page").messages.is_empty());

    finish(&mut e, &safari, "Safari works");
    let announcement = next(&mut e);
    assert!(said(&announcement).contains("Safari works"));
    assert!(
        said(&announcement).contains(r#""messages":[]"#),
        "nobody wrote the request, so it must not read as the user's words"
    );
    finish(&mut e, &announcement, "The release is ready.");
    let page = e.space(space, None).expect("page");
    let texts = page
        .messages
        .iter()
        .map(|m| m.message.text.as_str())
        .collect::<Vec<_>>();
    assert_eq!(texts, ["The release is ready."]);
    let quote = page.messages.first().and_then(|m| m.quote.as_ref());
    assert_eq!(quote.expect("the routine").text, "Release checks");
    assert!(e.topics(space).expect("topics").is_empty());

    assert!(e.due(at(due + 86_400)).expect("next day").is_none());
    assert_eq!(next(&mut e).directory.as_deref(), Some("/later".as_ref()));
}

#[test]
fn a_queued_launch_survives_a_restart_and_starts_once() {
    let home = tempfile::tempdir().expect("home");
    let file = home.path().join("dux.db");
    let open = || Engine::open(Connection::open(&file).expect("database")).expect("engine");
    let mut e = open();
    let space = conversation(&mut e);
    let checks = workflow(&mut e, space, "nightly");
    let due = schedule(&mut e, space, checks, Notify::OnFailure);
    assert!(e.due(at(due)).expect("tick").is_none());
    drop(e);
    let mut e = open();
    assert!(e.due(at(due)).expect("the same occurrence").is_none());
    let job = next(&mut e);
    drop(e);
    let mut e = open();
    let continued = next(&mut e);
    assert_eq!(continued.id, job.id, "the same step goes on");
    assert!(e.ready().expect("one model call").is_none());
    e.begin_call(continued.scope(), "return 1".into(), None, None)
        .expect("code outside the saved steps");
    drop(e);
    let mut e = open();
    // The step might repeat an effect now, so the only thing left to do is telling the user.
    let announcement = next(&mut e);
    assert!(said(&announcement).contains("interrupted"));
    assert!(e.ready().expect("no repeated model call").is_none());
    let task = e.tasks(space).expect("tasks").remove(0);
    assert_eq!(task.state, TaskState::Blocked);
    let waiting = needs_you(&e.db, space).expect("attention");
    assert_eq!(waiting.len(), 1);
    assert_eq!(waiting.first().expect("one").task, Some(task.id));
    assert_eq!(task.workers, [job.id]);
}

#[test]
fn a_failed_check_starts_its_workflow_once_and_a_passing_one_does_not() {
    let (mut e, space) = engine();
    let triage = workflow(&mut e, space, "triage");
    trigger(&mut e, space, "check.finished", Some("failed"), triage);
    webhook(&mut e, space, "one", "passed");
    assert!(e.ready().expect("nothing to do").is_none());
    webhook(&mut e, space, "two", "failed");
    webhook(&mut e, space, "two", "failed");
    webhook(&mut e, space, "three", "failed");
    let first = next(&mut e);
    assert!(first.board.to_string().contains(r#""build":"42""#));
    assert!(e.ready().expect("one at a time").is_none());
    assert_eq!(e.tasks(space).expect("tasks").len(), 1);
    e.progress(first.id, first.attempt, Progress::Failed("No access"))
        .expect("fail");
    let announcement = next(&mut e);
    assert!(said(&announcement).contains("No access"));
    finish(&mut e, &announcement, "Triage failed.");
    next(&mut e);
    assert_eq!(e.tasks(space).expect("tasks").len(), 2);
}

#[test]
fn work_started_by_a_trigger_starts_no_other_trigger() {
    let (mut e, space) = engine();
    let triage = workflow(&mut e, space, "triage");
    let nightly = workflow(&mut e, space, "nightly");
    trigger(&mut e, space, "task.failed", None, triage);
    let due = schedule(&mut e, space, nightly, Notify::Never);
    assert!(e.due(at(due)).expect("tick").is_none());
    for _ in 0..2 {
        let job = next(&mut e);
        e.progress(job.id, job.attempt, Progress::Failed("Broken"))
            .expect("fail");
    }
    let announcement = next(&mut e);
    finish(&mut e, &announcement, "Triage failed too.");
    assert!(e.ready().expect("the chain ends").is_none());
    assert_eq!(e.tasks(space).expect("tasks").len(), 2);
}

#[test]
fn invalid_automations_are_refused_before_they_are_stored() {
    let (mut e, space) = engine();
    let checks = workflow(&mut e, space, "checks");
    let mut spec = Schedule {
        request_id: Uuid::new_v4(),
        script: Some("missing@1".into()),
        workflow: Some(checks),
        cron: "0 2 * * *".into(),
        timezone: "UTC".into(),
        notify: Notify::Always,
        input: json!({}),
    };
    assert!(e.schedule(space, spec.clone()).is_err());
    spec.script = None;
    spec.notify = Notify::OnChange;
    assert!(e.schedule(space, spec.clone()).is_err());
    spec.notify = Notify::Always;
    spec.workflow = Some("missing@1".into());
    assert!(e.schedule(space, spec).is_err());
    assert!(!has_outcome("task.failed", "failed"));
    assert!(
        e.automations(space)
            .expect("list")
            .sections
            .iter()
            .all(|s| s.key == "workflows")
    );
}

#[test]
fn the_list_says_what_repeats_in_plain_words() {
    let (mut e, space) = engine();
    assert!(e.automations(space).expect("empty").sections.is_empty());
    workflow(&mut e, space, "release-checks");
    let checks = workflow(&mut e, space, "release-checks");
    schedule(&mut e, space, checks.clone(), Notify::Always);
    trigger(&mut e, space, "check.finished", Some("failed"), checks);
    webhook(&mut e, space, "one", "failed");
    next(&mut e);
    let lines = e
        .automations(space)
        .expect("list")
        .sections
        .into_iter()
        .flat_map(|s| s.items)
        .map(|i| (i.title, i.detail, i.last))
        .collect::<Vec<_>>();
    let line = |title: &str, detail: &str, last| (title.to_owned(), detail.to_owned(), last);
    assert_eq!(
        lines,
        [
            line("Release checks", "2 steps", Some(Outcome::Running)),
            line("Release checks", "Every day at 02:00 (UTC)", None),
            line("CI fails", "Starts Release checks", Some(Outcome::Running)),
        ]
    );
    for (cron, words) in [
        ("30 9 * * 1-5", "Weekdays at 09:30"),
        ("0 9 * * MON", "Mondays at 09:00"),
        ("*/15 * * * *", "Every 15 minutes"),
        ("0 9 1 * *", "0 9 1 * *"),
    ] {
        assert_eq!(when(cron), words);
    }
}
