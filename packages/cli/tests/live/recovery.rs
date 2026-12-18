use super::*;

#[test]
fn live_clients_recover_a_run_after_server_loss_and_only_one_decision_wins() {
    let root = tempfile::tempdir().expect("test directory");
    let home = root.path().join("profile");
    let (server, endpoint) = serve(&home);
    let response = agent()
        .get(format!("http://127.0.0.1:{}/v1/events", endpoint.port))
        .call()
        .expect("the server must respond");
    assert_eq!(response.status(), 401);
    let mut feed = events(&endpoint, "events");
    assert_eq!(feed.next(), Some(Value::Null));
    assert_eq!(
        start(&home, "reviewed", "Recover; Write tests").id,
        RunId(1)
    );
    let first = feed
        .next()
        .expect("a new task must arrive on the live feed");
    assert_eq!(first.get("task"), Some(&json!("Recover; Write tests")));
    drop(feed);
    drop(server);

    let (_server, endpoint) = serve(&home);
    let mut feed = events(&endpoint, "runs/1/events");
    let pending = feed
        .find(|run| run.get("state") == Some(&json!("awaiting_approval")))
        .expect("startup must resume the unfinished workflow");
    let client = client(&home);
    assert!(client.export(RunId(1)).is_err());
    let url = format!("http://127.0.0.1:{}/v1/runs/1/decision", endpoint.port);
    let decide = |token: Uuid, allow: bool| {
        agent()
            .post(&url)
            .header("Authorization", format!("Bearer {}", endpoint.token))
            .send_json(json!({"approval": token, "allow": allow}))
            .expect("the server must decide")
            .status()
    };
    assert_eq!(decide(Uuid::new_v4(), true), 409);
    let approval = serde_json::from_value(pending.get("approval").expect("approval id").clone())
        .expect("approval UUID");
    let approved = client
        .decide(RunId(1), true)
        .expect("approve the pending run");
    assert_eq!(approved.status, Status::Approved);
    assert_eq!(decide(approval, false), 409);
    let final_run = feed.next().expect("a second client must see the approval");
    assert_eq!(final_run.get("state"), Some(&json!("approved")));
    assert_eq!(final_run.get("draft"), pending.get("draft"));
    assert_eq!(events(&endpoint, "runs/1/events").next(), Some(final_run));
    let note = client
        .export(RunId(1))
        .expect("an approved handoff can be read");
    assert_eq!(
        note,
        "# Recover\n\n- [ ] Write tests\n- [ ] Verify the result and record the evidence."
    );
    let db =
        rusqlite::Connection::open(home.join("dux.db")).expect("can inspect persisted history");
    let count: i64 = db
        .query_row("SELECT COUNT(*) FROM history WHERE run_id=1", [], |row| {
            row.get(0)
        })
        .expect("history view");
    assert_eq!(count, 6);
}

#[test]
fn rejecting_a_solo_run_blocks_export() {
    let root = tempfile::tempdir().expect("test directory");
    let home = root.path().join("profile");
    let (_server, endpoint) = serve(&home);
    start(&home, "solo", "Work");
    let mut feed = events(&endpoint, "runs/1/events");
    let pending = feed
        .find(|run| run.get("state") == Some(&json!("awaiting_approval")))
        .expect("solo must wait for approval");
    assert_eq!(pending.get("workflow"), Some(&json!("solo")));
    let client = client(&home);
    let rejected = client
        .decide(RunId(1), false)
        .expect("reject the pending run");
    assert_eq!(rejected.status, Status::Rejected);
    assert!(client.export(RunId(1)).is_err());
}

#[test]
fn stop_preserves_both_concurrent_runs() {
    let root = tempfile::tempdir().expect("test directory");
    let home = root.path().join("profile");
    let (mut server, _) = serve(&home);
    thread::scope(|scope| {
        let first = scope.spawn(|| start(&home, "reviewed", "First"));
        let second = start(&home, "reviewed", "Second");
        assert_ne!(first.join().expect("start must succeed").id, second.id);
    });
    client(&home)
        .stop(&home)
        .expect("the server must shut down");
    server.expect_success();
    assert!(!home.join("server.json").exists());
    let (_server, _) = serve(&home);
    let client = client(&home);
    let mut tasks = [1, 2].map(|id| {
        client
            .show(RunId(id))
            .expect("the run must survive restart")
            .task
    });
    tasks.sort();
    assert_eq!(tasks, ["First", "Second"]);
}
