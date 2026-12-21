use super::*;
use crate::engine::chat::Progress;
use dux_protocol::{
    Status, Turn,
    approval::{Choice, StepRequest},
};

#[test]
fn old_profile_keeps_projects_and_gets_a_single_main() {
    let db = Connection::open_in_memory().expect("SQLite");
    db.execute_batch("PRAGMA foreign_keys=ON;
        CREATE TABLE spaces(id INTEGER PRIMARY KEY,directory TEXT NOT NULL,name TEXT NOT NULL,UNIQUE(directory,name)) STRICT;
        INSERT INTO spaces VALUES(12,'/project','Main');
        CREATE TABLE linked(space INTEGER REFERENCES spaces(id)) STRICT;
        INSERT INTO linked VALUES(12);").expect("old tables");
    let e = Engine::open(db).expect("upgrade");
    schema(&e.db).expect("second open");
    assert_eq!(
        spaces::directory(&e.db, 12).expect("existing path"),
        "/project"
    );
    let main = e
        .profile(AccountState::Ready)
        .expect("main after migration")
        .main_space_id;
    assert_ne!(main, 12);
    assert_eq!(
        e.space(main, None).expect("personal spaces").names,
        ["Main"]
    );
    assert!(
        !e.db
            .prepare("PRAGMA foreign_key_check")
            .expect("check")
            .exists([])
            .expect("references intact")
    );
    assert!(e.db.execute("DELETE FROM spaces WHERE id=12", []).is_err());
}

#[test]
fn no_receipt_until_ready_and_replays_survive_a_full_queue() {
    let mut e = Engine::open(Connection::open_in_memory().expect("database")).expect("engine");
    let space = e
        .profile(AccountState::Ready)
        .expect("profile")
        .main_space_id;
    let input = Turn::new("Submit only once");
    assert!(matches!(
        e.turn(space, input.clone(), AccountState::SetupRequired),
        Err(Fault::Conflict("setup_required"))
    ));
    assert!(matches!(
        e.turn(space, input.clone(), AccountState::LimitReached),
        Err(Fault::Conflict("limit_reached"))
    ));
    let receipt = e
        .turn(space, input.clone(), AccountState::Ready)
        .expect("first accepted request");
    for i in 1..64 {
        e.turn(space, Turn::new(format!("Queued {i}")), AccountState::Ready)
            .expect("free capacity");
    }
    assert!(matches!(
        e.turn(space, Turn::new("Wait"), AccountState::Ready),
        Err(Fault::Busy)
    ));
    assert_eq!(
        e.turn(space, input, AccountState::Ready)
            .expect("request replay"),
        receipt
    );
    assert_eq!(
        e.ready().expect("schedule").expect("ready").id,
        receipt.run_id
    );
}

#[test]
fn an_expired_action_wakes_its_conversation_and_cannot_run() {
    let mut e = Engine::open(Connection::open_in_memory().expect("database")).expect("engine");
    let space = e
        .profile(AccountState::Ready)
        .expect("profile")
        .main_space_id;
    let receipt = e
        .turn(space, Turn::new("Compare notes"), AccountState::Ready)
        .expect("accepted");
    let job = e.ready().expect("schedule").expect("job");
    let step = StepRequest::Helper {
        helper: "editor@1".into(),
        task: "Edit notes".into(),
        sources: vec![receipt.message_id],
    };
    e.progress(job.id, job.attempt, Progress::Proposal(step, None))
        .expect("propose");
    e.db.execute("UPDATE proposals SET expires=0", [])
        .expect("simulate expiry");
    let run = e.get(Some(job.id)).expect("fetch").expect("pending");
    let id = match run.status {
        Status::AwaitingApproval { approval } => Some(approval),
        _ => None,
    }
    .expect("approval id");
    assert!(e.expire_proposals().expect("expire"));
    assert_eq!(e.approval(id).expect("details").state, "expired");
    assert!(
        e.choose(
            id,
            Choice {
                request_id: Uuid::new_v4(),
                attempt_id: job.attempt,
                expected_revision: 1,
                allow: true
            }
        )
        .is_err()
    );
    let resumed = e.ready().expect("schedule").expect("requeued");
    assert_eq!(resumed.id, job.id);
    assert!(
        e.approved_step(job.id, job.attempt)
            .expect("expired operation")
            .is_none()
    );
}

#[test]
fn work_started_in_main_outlives_a_failed_answer_and_its_own_failure_is_reported() {
    let mut e = Engine::open(Connection::open_in_memory().expect("database")).expect("engine");
    let space = e
        .profile(AccountState::Ready)
        .expect("profile")
        .main_space_id;
    e.turn(space, Turn::new("Compare notes"), AccountState::Ready)
        .expect("accept");
    let job = e.ready().expect("ready").expect("turn");
    e.create_task(
        crate::engine::code::Scope {
            space,
            run: job.id,
            attempt: job.attempt,
        },
        serde_json::from_value(serde_json::json!({"goal":"Compare"})).expect("task input"),
    )
    .expect("hand over");
    e.progress(job.id, job.attempt, Progress::Failed("Offline"))
        .expect("fail");
    let coordinator = e.ready().expect("ready").expect("a separate coordinator");
    assert!(coordinator.coordinates() && coordinator.id != job.id);
    e.turn(space, Turn::new("Next question"), AccountState::Ready)
        .expect("accept");
    let next = e.ready().expect("ready").expect("the queue keeps moving");
    assert!(!next.report && !next.coordinates());
    e.progress(
        coordinator.id,
        coordinator.attempt,
        Progress::Failed("Offline"),
    )
    .expect("fail");
    let report = e.ready().expect("ready").expect("report");
    assert!(report.report);
}

#[test]
fn projects_reuse_names_but_never_repeat_one_inside_a_project() {
    let mut e = Engine::open(Connection::open_in_memory().expect("database")).expect("engine");
    let main = e
        .profile(AccountState::Ready)
        .expect("profile")
        .main_space_id;
    let mut open = |folder: &str, name: Option<&str>| {
        e.open_project(Uuid::new_v4(), folder.into(), name.map(Into::into))
    };
    let shop = open("/shop", None).expect("new project");
    assert_eq!(shop.name, "General");
    assert_eq!(open("/shop", None).expect("same project"), shop);
    let site = open("/site", None).expect("another project");
    assert_ne!(site.id, shop.id);
    let fixes = open("/shop", Some("Fixes")).expect("second space");
    for taken in ["fixes", "main"] {
        assert!(matches!(
            open("/shop", Some(taken)),
            Err(Fault::Conflict(_))
        ));
    }
    let moved = open("/site", Some("Fixes")).expect("same name elsewhere");
    assert!(matches!(
        e.set_folder(moved.id, Some("/shop".into())),
        Err(Fault::Conflict(_))
    ));
    let folder = |e: &Engine, id| {
        let page = e.space(main, None).expect("page");
        let space = page.spaces.into_iter().find(|s| s.id == id);
        space.expect("listed").folder
    };
    assert_eq!(folder(&e, moved.id).as_deref(), Some("/site"));
    assert_eq!(folder(&e, fixes.id).as_deref(), Some("/shop"));
    assert_eq!(folder(&e, main), None);
}

#[test]
fn a_retried_project_request_returns_the_first_space() {
    let mut e = Engine::open(Connection::open_in_memory().expect("database")).expect("engine");
    let id = Uuid::new_v4();
    let first = e
        .open_project(id, "/shop".into(), Some("Fixes".into()))
        .expect("create");
    let again = e
        .open_project(id, "/shop".into(), Some("Fixes".into()))
        .expect("retry");
    assert_eq!(first, again);
    assert!(e.open_project(id, "/other".into(), None).is_err());
}

#[test]
fn work_an_older_server_left_with_the_answering_run_is_reported_and_can_continue() {
    let mut e = Engine::open(Connection::open_in_memory().expect("database")).expect("engine");
    let space = e
        .profile(AccountState::Ready)
        .expect("profile")
        .main_space_id;
    e.turn(space, Turn::new("Compare notes"), AccountState::Ready)
        .expect("accept");
    let job = e.ready().expect("ready").expect("turn");
    let scope = crate::engine::code::Scope {
        space,
        run: job.id,
        attempt: job.attempt,
    };
    let task = e
        .create_task(
            scope,
            serde_json::from_value(serde_json::json!({"goal":"Compare"})).expect("task input"),
        )
        .expect("task");
    // One agent used to answer in Main and coordinate its own task.
    e.db.execute(
        "INSERT INTO members(run,task,role) VALUES(?1,?2,'owner')",
        params![job.id.0, task.id],
    )
    .expect("old membership");
    e.db.execute(
        "UPDATE tasks SET owner=?1,state='active',wake=0 WHERE id=?2",
        params![job.id.0, task.id],
    )
    .expect("old owner");
    e.interrupt_chat().expect("restart");

    let report = e.ready().expect("ready").expect("report");
    assert!(report.report);
    e.progress(report.id, report.attempt, Progress::Failed("Offline"))
        .expect("published as filed");
    let blocked = e.task(space, task.id).expect("task");
    e.task_control(
        space,
        task.id,
        "resume",
        dux_protocol::TaskControl {
            request_id: Uuid::new_v4(),
            expected_revision: blocked.revision,
            text: None,
        },
    )
    .expect("continue");
    let next = e.ready().expect("ready").expect("a separate coordinator");
    assert!(next.coordinates() && next.id != job.id);
}
