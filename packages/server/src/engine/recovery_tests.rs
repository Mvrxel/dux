//! What a run remembers across attempts, and which work a restarted server continues.

use super::{
    Engine, Fault,
    chat::{Command, Generation, Progress},
    code::{Admission, Scope},
    transcript,
    workflows::Link,
};
use dux_protocol::{Control, OpenSpace, Prompt, RunId, Status, Steer, TaskControl};
use rusqlite::Connection;
use serde_json::{Value, json};
use std::path::Path;
use uuid::Uuid;

fn open(file: &Path) -> Engine {
    Engine::open(Connection::open(file).expect("database")).expect("engine")
}

fn project(engine: &mut Engine) -> i64 {
    engine
        .open_space(OpenSpace {
            directory: "/project".into(),
            name: "dev".into(),
        })
        .expect("space")
        .id
}

fn prompt(engine: &mut Engine, space: i64) -> Generation {
    let (_, job) = engine
        .prompt(space, Prompt::new("test", "Check login"))
        .expect("admit");
    job.expect("job")
}

/// Records one finished model step with a call that returned `value`.
fn step(engine: &mut Engine, scope: Scope, call: &str, value: Value) {
    let item = json!({"type":"custom_tool_call","call_id":call,"input":"return 1"});
    engine
        .progress(scope.run, scope.attempt, Progress::Step(vec![item]))
        .expect("save the step");
    let id = engine
        .begin_call(scope, "return 1".into(), Some(call.into()), None)
        .expect("start");
    engine
        .end_call(scope, id, value, true, 1)
        .expect("save the result");
}

fn status(engine: &Engine, run: RunId) -> Status {
    let run = engine.get(Some(run)).expect("read").expect("run");
    run.status
}

fn saved(engine: &Engine, run: RunId) -> i64 {
    transcript::steps(&engine.db, run).expect("count")
}

#[test]
fn a_helper_keeps_its_steps_and_notes_while_it_waits_for_an_answer() {
    let mut e = Engine::open(Connection::open_in_memory().expect("database")).expect("engine");
    let space = project(&mut e);
    let responder = prompt(&mut e, space).scope();
    e.create_task(
        responder,
        serde_json::from_value(json!({"goal":"Login"})).expect("task input"),
    )
    .expect("hand over");
    e.progress(responder.run, responder.attempt, Progress::Completed(None))
        .expect("responder is done");
    let owner = e.ready().expect("ready").expect("coordinator").scope();
    let mut helper = |peers| {
        let origin = Admission {
            link: Some(Link::Child(peers)),
            execute: None,
            parent: Some(owner.run),
            schedule: None,
        };
        let (_, job) = e
            .admit(space, Prompt::new("test", "Check Safari"), Some(origin))
            .expect("spawn");
        job.expect("job").scope()
    };
    let b = helper(vec![]);
    let a = helper(vec![b.run]);
    e.progress(
        owner.run,
        owner.attempt,
        Progress::Directive(
            serde_json::from_value(json!({"kind":"wait"})).expect("directive"),
            None,
        ),
    )
    .expect("the coordinator waits");
    e.communicate(b, "agent.send", json!(a.run), "Use port 80".into(), 60)
        .expect("note");
    assert_eq!(e.arrivals(a).expect("read the note").len(), 1);
    step(&mut e, a, "read", json!("Cookie is dropped"));
    let question = e
        .communicate(a, "agent.ask", json!(b.run), "Which version?".into(), 60)
        .expect("ask");
    let wait = json!({"kind":"wait","question":question});
    let wait = serde_json::from_value(wait).expect("directive");
    e.progress(a.run, a.attempt, Progress::Directive(wait, None))
        .expect("wait for the answer");
    e.communicate(b, "agent.answer", json!(question), "Safari 18".into(), 60)
        .expect("answer");
    let resumed = e.ready().expect("ready").expect("the answer wakes it");
    assert_eq!(resumed.id, a.run);
    let known = json!(resumed.transcript).to_string();
    assert!(
        known.contains("Use port 80") && known.contains("Cookie is dropped"),
        "{known}"
    );
    let news = e.arrivals(resumed.scope()).expect("read the answer");
    assert!(json!(news).to_string().contains("Safari 18"));
}

#[test]
fn work_that_keeps_stopping_the_server_waits_for_the_user_after_ten_restarts() {
    let file = tempfile::NamedTempFile::new().expect("database file");
    let mut engine = open(file.path());
    let space = project(&mut engine);
    let first = prompt(&mut engine, space);
    step(&mut engine, first.scope(), "read", json!("kept"));
    for _ in 0..10 {
        engine = open(file.path());
        assert_eq!(status(&engine, first.id), Status::Queued);
        let job = engine.ready().expect("ready").expect("continue");
        assert_eq!(job.id, first.id);
        assert!(json!(job.transcript).to_string().contains("kept"));
        assert!(engine.ready().expect("ready").is_none(), "only once");
    }
    engine = open(file.path());
    assert_eq!(status(&engine, first.id), Status::Interrupted);
    assert!(engine.ready().expect("ready").is_none());

    let run = engine.get(Some(first.id)).expect("read").expect("run");
    let attempt = run.chat.expect("chat").attempt_id;
    let (_, job) = engine
        .control(space, first.id, Command::Resume(Control::new(attempt)))
        .expect("the user continues it");
    let job = job.expect("job");
    assert!(json!(job.transcript).to_string().contains("kept"));
    engine
        .progress(job.id, job.attempt, Progress::Completed(None))
        .expect("finish");
    assert_eq!(saved(&engine, first.id), 0, "finished work keeps no steps");
}

#[test]
fn stopping_work_that_waits_after_a_restart_keeps_it_stopped() {
    let file = tempfile::NamedTempFile::new().expect("database file");
    let mut engine = open(file.path());
    let space = project(&mut engine);
    let job = prompt(&mut engine, space);
    step(&mut engine, job.scope(), "read", json!("kept"));
    let mut engine = open(file.path());
    engine
        .control(space, job.id, Command::Cancel(Control::new(job.attempt)))
        .expect("stop");
    assert!(engine.ready().expect("ready").is_none());
    let engine = open(file.path());
    assert_eq!(status(&engine, job.id), Status::Cancelled);
    assert_eq!(saved(&engine, job.id), 1, "the user can still continue it");
}

#[test]
fn an_external_agent_is_not_started_again_by_a_restart() {
    let file = tempfile::NamedTempFile::new().expect("database file");
    let mut engine = open(file.path());
    let space = project(&mut engine);
    let owner = prompt(&mut engine, space);
    let origin = Admission {
        link: None,
        execute: None,
        parent: Some(owner.id),
        schedule: None,
    };
    let (external, _) = engine
        .admit(space, Prompt::new("external:codex", "Check"), Some(origin))
        .expect("external agent");
    let engine = open(file.path());
    assert_eq!(status(&engine, external.id), Status::Interrupted);
    assert_eq!(status(&engine, owner.id), Status::Queued);
}

#[test]
fn a_profile_from_an_older_server_opens_and_never_repeats_what_its_code_did() {
    let file = tempfile::NamedTempFile::new().expect("database file");
    let mut engine = open(file.path());
    let space = project(&mut engine);
    let job = prompt(&mut engine, space);
    let ran = prompt(&mut engine, space);
    step(&mut engine, ran.scope(), "write", json!("done"));
    engine
        .db
        .execute_batch(
            "ALTER TABLE code_ops DROP COLUMN label; ALTER TABLE code_ops DROP COLUMN result;
             DROP TRIGGER run_ended; DROP TRIGGER run_completed;
             DROP TABLE transcript; DROP TABLE steers; DROP TABLE restarts;",
        )
        .expect("the older layout");
    drop(engine);
    let mut engine = open(file.path());
    let next = engine.ready().expect("ready").expect("continue");
    assert_eq!(next.id, job.id);
    assert!(next.transcript.is_empty());
    assert_eq!(next.current.len(), 1);
    assert_eq!(status(&engine, ran.id), Status::Interrupted);
    assert!(engine.ready().expect("ready").is_none());
    drop(engine);
    open(file.path());
}

#[test]
fn an_instruction_for_a_task_reaches_its_working_coordinator_without_stopping_it() {
    let mut e = Engine::open(Connection::open_in_memory().expect("database")).expect("engine");
    let space = project(&mut e);
    let responder = prompt(&mut e, space).scope();
    let task = e
        .create_task(
            responder,
            serde_json::from_value(json!({"goal":"Login"})).expect("task input"),
        )
        .expect("hand over");
    e.progress(responder.run, responder.attempt, Progress::Completed(None))
        .expect("responder is done");
    let owner = e.ready().expect("ready").expect("coordinator").scope();
    let revision = e.task(space, task.id).expect("task").revision;
    let input = |revision| TaskControl {
        request_id: Uuid::new_v4(),
        expected_revision: revision,
        text: Some("Also cover Safari".into()),
    };
    let steered = e
        .task_control(space, task.id, "steer", input(revision))
        .expect("steer");
    assert_eq!(steered.coordinator, Some(owner.run));
    assert!(matches!(
        e.task_control(space, task.id, "steer", input(revision)),
        Err(Fault::Conflict(_))
    ));
    let complete = json!({"kind":"complete","summary":"Done"});
    let complete = serde_json::from_value(complete).expect("directive");
    assert!(matches!(
        e.progress(
            owner.run,
            owner.attempt,
            Progress::Directive(complete, None)
        ),
        Err(Fault::Conflict(_))
    ));
    let read = e.arrivals(owner).expect("next step");
    assert!(json!(read).to_string().contains("Also cover Safari"));
    assert!(e.ready().expect("no second coordinator").is_none());
}

#[test]
fn waiting_instructions_are_bounded_and_reach_the_model_in_order() {
    let mut e = Engine::open(Connection::open_in_memory().expect("database")).expect("engine");
    let space = project(&mut e);
    let job = prompt(&mut e, space);
    let mut steer = |text: String| e.control(space, job.id, Command::Steer(Steer::new(text)));
    for n in 0..8 {
        let (_, next) = steer(format!("Step {n}")).expect("instruction");
        assert!(next.is_none());
    }
    assert!(matches!(steer("Too many".into()), Err(Fault::Conflict(_))));
    let read = e.arrivals(job.scope()).expect("next step");
    let read = read.iter().filter_map(|item| item.get("content")?.as_str());
    let expected = (0..8).map(|n| format!("Step {n}")).collect::<Vec<_>>();
    assert_eq!(read.collect::<Vec<_>>(), expected);
    assert!(e.arrivals(job.scope()).expect("read once").is_empty());
}
