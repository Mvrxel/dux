use super::*;

#[test]
fn request_retries_and_competing_approvals_execute_shell_only_once() {
    let fixture = Fixture::new();
    let server = fixture.serve();
    let space = server.space(&fixture, "code");
    let request_id = Uuid::new_v4();
    let run = server.eval(space, request_id, SHELL, json!({}));
    let pending = server.settled(run.id);
    let approval = decision(&pending).approval;
    let retry = server.eval(space, request_id, SHELL, json!({}));
    assert_eq!(retry.id, run.id);
    assert_eq!(attempt(&retry), attempt(&pending));
    assert_eq!(decision(&retry).approval, approval);
    assert!(!fixture.project.join("executions.txt").exists());

    let barrier = Barrier::new(2);
    let outcomes = thread::scope(|scope| {
        let approve = || {
            let client = Client::discover(&fixture.home).expect("each approver must connect");
            barrier.wait();
            client.answer(
                run.id,
                Decision {
                    approval,
                    allow: true,
                },
            )
        };
        let first = scope.spawn(approve);
        let second = approve();
        [
            first.join().expect("the competing approver must finish"),
            second,
        ]
    });
    assert_eq!(outcomes.iter().filter(|result| result.is_ok()).count(), 1);
    assert_eq!(answer(&server.settled(run.id)), json!({"done": true}));
    assert_eq!(
        fs::read_to_string(fixture.project.join("executions.txt"))
            .expect("the approved shell command must execute"),
        "x"
    );

    assert_eq!(server.eval(space, request_id, SHELL, json!({})).id, run.id);
    assert_eq!(answer(&server.settled(run.id)), json!({"done": true}));
    assert_eq!(
        fs::read_to_string(fixture.project.join("executions.txt"))
            .expect("read the execution count after retry"),
        "x"
    );
    assert_eq!(
        server
            .client
            .space(space, None)
            .expect("read the run history")
            .entries
            .len(),
        1
    );
}

#[test]
fn cancellation_invalidates_approval_and_retries_cannot_revive_the_effect() {
    let fixture = Fixture::new();
    let server = fixture.serve();
    let space = server.space(&fixture, "code");
    let request_id = Uuid::new_v4();
    let run = server.eval(space, request_id, SHELL, json!({}));
    let pending = server.settled(run.id);
    let approval = decision(&pending);
    let control = Control::new(attempt(&pending));
    let cancelled = server
        .client
        .chat(space)
        .cancel(run.id, &control)
        .expect("cancel the pending code attempt");
    assert_eq!(cancelled.status, Status::Cancelled);
    assert!(server.client.answer(run.id, approval).is_err());
    let retry = server.eval(space, request_id, SHELL, json!({}));
    assert_eq!(retry.id, run.id);
    assert_eq!(server.settled(run.id).status, Status::Cancelled);
    assert!(!fixture.project.join("executions.txt").exists());
}

#[test]
fn restart_interrupts_pending_approval_without_replaying_the_effect() {
    let fixture = Fixture::new();
    let server = fixture.serve();
    let space = server.space(&fixture, "code");
    let request_id = Uuid::new_v4();
    let run = server.eval(space, request_id, SHELL, json!({}));
    let pending = server.settled(run.id);
    let approval = decision(&pending);
    drop(server);

    let server = fixture.serve();
    let interrupted = server.settled(run.id);
    assert_eq!(interrupted.status, Status::Interrupted, "{interrupted:?}");
    assert!(server.client.answer(run.id, approval).is_err());
    let retry = server.eval(space, request_id, SHELL, json!({}));
    assert_eq!(retry.id, run.id);
    assert_eq!(server.settled(run.id).status, Status::Interrupted);
    assert!(!fixture.project.join("executions.txt").exists());
}

#[test]
fn controls_require_the_owning_space_and_current_attempt() {
    let fixture = Fixture::new();
    let server = fixture.serve();
    let owner = server.space(&fixture, "owner");
    let other = server.space(&fixture, "other");
    let run = server.eval(owner, Uuid::new_v4(), SHELL, json!({}));
    let pending = server.settled(run.id);
    let control = Control::new(attempt(&pending));
    assert!(server.client.chat(other).cancel(run.id, &control).is_err());
    assert!(server.client.chat(other).resume(run.id, &control).is_err());
    assert!(
        server
            .client
            .chat(other)
            .steer(run.id, &Steer::new("replace the code"))
            .is_err()
    );
    assert!(
        server
            .client
            .chat(owner)
            .cancel(run.id, &Control::new(Uuid::new_v4()))
            .is_err()
    );
    assert_eq!(
        server
            .client
            .show(run.id)
            .expect("read after rejected controls"),
        pending
    );
    assert!(
        server
            .client
            .space(other, None)
            .expect("read the unrelated space")
            .entries
            .is_empty()
    );
    assert!(!fixture.project.join("executions.txt").exists());

    let cancelled = server
        .client
        .chat(owner)
        .cancel(run.id, &control)
        .expect("the owning space can cancel its attempt");
    assert_eq!(cancelled.status, Status::Cancelled);
    assert!(
        server
            .client
            .chat(other)
            .resume(run.id, &Control::new(attempt(&cancelled)))
            .is_err()
    );
    assert_eq!(
        server
            .client
            .show(run.id)
            .expect("cross-space resume must preserve cancellation")
            .status,
        Status::Cancelled
    );
}
