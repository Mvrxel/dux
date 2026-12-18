use super::*;

#[test]
fn workflow_definitions_validate_dependencies_and_keep_pinned_versions_after_restart() {
    let fixture = Fixture::new();
    let server = fixture.serve();
    let space = server.space(&fixture, "definitions");
    assert_eq!(server.seed(space, "echo", ECHO), "echo@1");
    let first = one_step("validated", "echo@1");
    let save = json!({"request_id": Uuid::new_v4(), "definition": first});
    let route = format!("spaces/{space}/workflows");
    assert_eq!(server.post(&route, &save).json(), json!("validated@1"));
    assert_eq!(server.post(&route, &save).json(), json!("validated@1"));
    assert_eq!(server.get(&format!("{route}/validated@1")).json(), first);

    let invalid_steps = [
        json!([
            {"id":"a", "needs":["b"], "script":"echo@1"},
            {"id":"b", "needs":["a"], "script":"echo@1"},
        ]),
        json!([{"id":"self", "needs":["self"], "script":"echo@1"}]),
        json!([{"id":"orphan", "needs":["missing"], "script":"echo@1"}]),
        json!([{"script":"echo@1"}]),
        json!([{"id":"", "script":"echo@1"}]),
        json!([{"id":"same", "script":"echo@1"}, {"id":"same", "script":"echo@1"}]),
        json!([{"id":"unpinned", "script":"echo"}]),
        json!([{"id":"project", "script":"project:echo"}]),
        json!([{"id":"latest", "script":"echo@latest"}]),
    ];
    for steps in invalid_steps {
        let reply = server.post(
            &route,
            &json!({"request_id": Uuid::new_v4(), "definition": definition("validated", steps)}),
        );
        assert!(
            matches!(reply.status, 400 | 422),
            "invalid definitions must be rejected, HTTP {}: {}",
            reply.status,
            reply.body
        );
    }

    let second = definition(
        "validated",
        json!([
            {"id":"second", "needs":["first"], "script":"echo@1"},
            {"id":"first", "needs":[], "script":"echo@1"},
        ]),
    );
    assert_eq!(server.save(space, &second), "validated@2");
    drop(server);

    let server = fixture.serve();
    assert_eq!(server.post(&route, &save).json(), json!("validated@1"));
    assert_eq!(server.get(&format!("{route}/validated@1")).json(), first);
    assert_eq!(server.get(&format!("{route}/validated@2")).json(), second);
    assert!(array(&server.get(&format!("spaces/{space}/tasks")).json()).is_empty());
}

#[test]
fn workflow_runs_bind_input_and_dependency_results_to_pinned_scripts() {
    let fixture = Fixture::new();
    let server = fixture.serve();
    let space = server.space(&fixture, "dependency-inputs");
    assert_eq!(server.seed(space, "echo", ECHO), "echo@1");
    let workflow = definition(
        "diamond",
        json!([
            {"id":"finish", "needs":["left", "right"], "script":"echo@1"},
            {"id":"right", "needs":["root"], "script":"echo@1"},
            {"id":"left", "needs":["root"], "script":"echo@1"},
            {"id":"root", "script":"echo@1"},
        ]),
    );
    let reference = server.save(space, &workflow);
    assert_eq!(reference, "diamond@1");
    assert_eq!(
        server.seed(space, "echo", "return {wrongVersion: true};"),
        "echo@2"
    );
    let input = json!({"message":"workflow input", "nested":{"values":[1, false, null]}});
    let started = server.start(space, &reference, Uuid::new_v4(), &input);
    let id = integer(&started, "id");
    let task = server.settled(space, id);
    assert_eq!(state(&task), "completed", "{task}");
    assert_eq!(array(task.get("steps").expect("task steps")).len(), 4);
    let root = json!({"input":input, "needs":{}});
    let branch = json!({"input":input, "needs":{"root":root}});
    let finish = json!({"input":input, "needs":{"left":branch, "right":branch}});
    let run_ids = [
        server.assert_result(space, &task, "root", &root),
        server.assert_result(space, &task, "left", &branch),
        server.assert_result(space, &task, "right", &branch),
        server.assert_result(space, &task, "finish", &finish),
    ];
    assert_eq!(run_ids.into_iter().collect::<HashSet<_>>().len(), 4);
    let history = server.history(space, id);
    assert_history(&history);
    assert_eq!(server.history(space, id), history);
    let tasks = server.get(&format!("spaces/{space}/tasks")).json();
    assert_eq!(array(&tasks), &[task]);
}

#[test]
fn a_failed_step_fails_the_task_without_starting_its_dependents() {
    let fixture = Fixture::new();
    let server = fixture.serve();
    let space = server.space(&fixture, "failure");
    server.seed(
        space,
        "conditional",
        "if (input.input?.fail) throw new Error('deliberate orchestration failure'); return {ok: true};",
    );
    let reference = server.save(
        space,
        &definition(
            "failure",
            json!([
                {"id":"dependent", "needs":["first"], "script":"conditional@1"},
                {"id":"first", "script":"conditional@1"},
            ]),
        ),
    );
    let started = server.start(space, &reference, Uuid::new_v4(), &json!({"fail":true}));
    let id = integer(&started, "id");
    let task = server.settled(space, id);
    assert_eq!(state(&task), "failed", "{task}");
    assert_eq!(state(step(&task, "first")), "failed");
    assert_eq!(
        state(&server.run(integer(step(&task, "first"), "run_id"))),
        "failed"
    );
    assert!(
        step(&task, "dependent")
            .get("run_id")
            .is_none_or(Value::is_null)
    );
    assert_ne!(state(step(&task, "dependent")), "completed");
    assert_history(&server.history(space, id));
    drop(server);

    let server = fixture.serve();
    assert_eq!(server.task(space, id), task);
}
