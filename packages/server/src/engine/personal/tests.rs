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
fn a_failed_main_task_keeps_the_queue_moving_without_a_separate_report() {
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
    .expect("promote");
    e.progress(job.id, job.attempt, Progress::Failed("Offline"))
        .expect("fail");
    assert!(e.ready().expect("the queue keeps moving").is_none());
    e.turn(space, Turn::new("Next question"), AccountState::Ready)
        .expect("accept");
    assert!(e.ready().expect("ready").is_some());
}
