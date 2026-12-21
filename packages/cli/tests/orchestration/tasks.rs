use super::*;

#[test]
fn starting_a_task_is_idempotent_and_payload_conflicts_survive_restart() {
    let fixture = Fixture::new();
    let server = fixture.serve();
    let space = server.space(&fixture, "run-retries");
    server.seed(space, "echo", ECHO);
    let reference = server.save(space, &one_step("retryable", "echo@1"));
    let request_id = Uuid::new_v4();
    let input = json!({"value":7, "nested":{"enabled":true}});
    let started = server.start(space, &reference, request_id, &input);
    let id = integer(&started, "id");
    assert_eq!(
        integer(&server.start(space, &reference, request_id, &input), "id"),
        id
    );
    let task = server.settled(space, id);
    assert_eq!(state(&task), "completed", "{task}");
    let run_id = integer(step(&task, "first"), "run_id");
    let history = server.history(space, id);
    assert_history(&history);
    let route = format!("spaces/{space}/workflows/{reference}/runs");
    let conflict = json!({"request_id":request_id, "input":{"value":8}});
    server.post(&route, &conflict).expect_status(409);
    drop(server);

    let server = fixture.serve();
    let retry = server.start(space, &reference, request_id, &input);
    assert_eq!(integer(&retry, "id"), id);
    assert_eq!(server.task(space, id), task);
    assert_eq!(integer(step(&retry, "first"), "run_id"), run_id);
    assert_eq!(server.history(space, id), history);
    server.post(&route, &conflict).expect_status(409);
    let tasks = server.get(&format!("spaces/{space}/tasks")).json();
    assert_eq!(array(&tasks), &[task]);
}

#[test]
fn cancelling_an_approval_waiting_step_retires_its_effect_and_is_durable_on_retry() {
    let fixture = Fixture::new();
    let server = fixture.serve();
    server.ask();
    let space = server.space(&fixture, "cancellation");
    let other_space = server.space(&fixture, "other-cancellation");
    server.seed(
        space,
        "pausable",
        "if (input.input?.pause) await shell.exec('printf forbidden > orchestration-effect.txt'); return {ok: true};",
    );
    let reference = server.save(
        space,
        &definition(
            "cancellable",
            json!([
                {"id":"first", "script":"pausable@1"},
                {"id":"dependent", "needs":["first"], "script":"pausable@1"},
            ]),
        ),
    );
    let start_id = Uuid::new_v4();
    let input = json!({"pause":true});
    let started = server.start(space, &reference, start_id, &input);
    let id = integer(&started, "id");
    let (pending, run) = server.approval(space, id, "first");
    let run_id = integer(&run, "id");
    let approval = run
        .get("approval")
        .expect("the effect must expose its pending approval");
    let revision = integer(&pending, "revision");
    let stale_revision = revision
        .checked_sub(1)
        .expect("a started step must have advanced its task revision");
    let route = format!("spaces/{space}/tasks/{id}/cancel");
    server
        .post(
            &route,
            &json!({
                "request_id":Uuid::new_v4(), "expected_revision":stale_revision,
            }),
        )
        .expect_status(409);
    assert_eq!(state(&server.run(run_id)), "awaiting_approval");
    let cancel = json!({"request_id":Uuid::new_v4(), "expected_revision":revision});
    let cancelled = server.post(&route, &cancel).json();
    assert_eq!(state(&cancelled), "cancelled", "{cancelled}");
    assert!(integer(&cancelled, "revision") > revision);
    assert_eq!(server.post(&route, &cancel).json(), cancelled);
    let foreign_route = format!("spaces/{other_space}/tasks/{id}/cancel");
    server.post(&foreign_route, &cancel).expect_status(404);
    let task = server.settled(space, id);
    assert_eq!(state(step(&task, "first")), "cancelled");
    assert!(
        step(&task, "dependent")
            .get("run_id")
            .is_none_or(Value::is_null)
    );
    let deadline = Instant::now() + TIMEOUT;
    loop {
        let run = server.run(run_id);
        if state(&run) == "cancelled" {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the cancelled task left a live step: {run}"
        );
        thread::sleep(POLL);
    }
    server
        .post(
            &format!("runs/{run_id}/decision"),
            &json!({"approval":approval, "allow":true}),
        )
        .expect_status(409);
    assert!(!fixture.project.join("orchestration-effect.txt").exists());
    let history = server.history(space, id);
    assert_history(&history);
    drop(server);

    let server = fixture.serve();
    assert_eq!(server.post(&route, &cancel).json(), cancelled);
    server.post(&foreign_route, &cancel).expect_status(404);
    assert_eq!(server.task(space, id), task);
    assert_eq!(server.history(space, id), history);
    assert_eq!(
        integer(&server.start(space, &reference, start_id, &input), "id"),
        id
    );
    server
        .post(
            &format!("runs/{run_id}/decision"),
            &json!({"approval":approval, "allow":true}),
        )
        .expect_status(409);
    assert!(!fixture.project.join("orchestration-effect.txt").exists());
}

#[test]
fn workflow_and_task_endpoints_require_authentication_and_isolate_spaces() {
    let fixture = Fixture::new();
    let server = fixture.serve();
    let dev = server.space(&fixture, "dev");
    let qa = server.space(&fixture, "qa");
    server.seed(dev, "echo", "return {space: 'dev'};");
    let workflow = one_step("isolated", "echo@1");
    assert_eq!(server.save(dev, &workflow), "isolated@1");
    server
        .get(&format!("spaces/{qa}/workflows/isolated@1"))
        .expect_status(404);
    let launch = json!({"request_id":Uuid::new_v4(), "input":{}});
    server
        .post(&format!("spaces/{qa}/workflows/isolated@1/runs"), &launch)
        .expect_status(404);
    let started = server.start(dev, "isolated@1", Uuid::new_v4(), &json!({}));
    let id = integer(&started, "id");
    let task = server.settled(dev, id);
    assert_eq!(state(&task), "completed", "{task}");
    assert!(array(&server.get(&format!("spaces/{qa}/tasks")).json()).is_empty());
    for route in [
        format!("spaces/{qa}/tasks/{id}"),
        format!("spaces/{qa}/tasks/{id}/history?after=0"),
    ] {
        server.get(&route).expect_status(404);
    }
    server
        .post(
            &format!("spaces/{qa}/tasks/{id}/cancel"),
            &json!({
                "request_id":Uuid::new_v4(), "expected_revision":integer(&task, "revision"),
            }),
        )
        .expect_status(404);

    for route in [
        format!("spaces/{dev}/workflows/isolated@1"),
        format!("spaces/{dev}/tasks"),
        format!("spaces/{dev}/tasks/{id}"),
        format!("spaces/{dev}/tasks/{id}/history?after=0"),
    ] {
        Reply::read(
            server
                .agent
                .get(server.url(&route))
                .call()
                .expect("unauthenticated GET must respond"),
        )
        .expect_status(401);
    }
    for (route, body) in [
        (
            format!("spaces/{dev}/workflows"),
            json!({"request_id":Uuid::new_v4(), "definition":workflow}),
        ),
        (format!("spaces/{dev}/workflows/isolated@1/runs"), launch),
        (
            format!("spaces/{dev}/tasks/{id}/cancel"),
            json!({"request_id":Uuid::new_v4(), "expected_revision":integer(&task, "revision")}),
        ),
    ] {
        Reply::read(
            server
                .agent
                .post(server.url(&route))
                .send_json(&body)
                .expect("unauthenticated POST must respond"),
        )
        .expect_status(401);
    }
    Reply::read(
        server
            .agent
            .get(server.url(&format!("spaces/{dev}/tasks")))
            .header("Authorization", format!("Bearer {}", Uuid::new_v4()))
            .call()
            .expect("an invalid bearer token must receive a response"),
    )
    .expect_status(401);

    assert_eq!(server.seed(qa, "echo", "return {space: 'qa'};"), "echo@1");
    assert_eq!(server.save(qa, &workflow), "isolated@1");
    let other = server.start(qa, "isolated@1", Uuid::new_v4(), &json!({}));
    let other_id = integer(&other, "id");
    assert_ne!(other_id, id);
    let other = server.settled(qa, other_id);
    server.assert_result(dev, &task, "first", &json!({"space":"dev"}));
    server.assert_result(qa, &other, "first", &json!({"space":"qa"}));
    assert_eq!(
        array(&server.get(&format!("spaces/{dev}/tasks")).json()),
        &[task]
    );
    assert_eq!(
        array(&server.get(&format!("spaces/{qa}/tasks")).json()),
        &[other]
    );
}
