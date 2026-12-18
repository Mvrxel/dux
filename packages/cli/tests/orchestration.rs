#![cfg(test)]
#![cfg(target_os = "linux")]

mod common;

use dux_local::Endpoint;
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    fs,
    path::PathBuf,
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};
use uuid::Uuid;

const TIMEOUT: Duration = Duration::from_secs(60);
const POLL: Duration = Duration::from_millis(50);
const ECHO: &str = "return {input: input.input, needs: input.needs};";

struct Fixture {
    _root: tempfile::TempDir,
    home: PathBuf,
    project: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().expect("an isolated orchestration directory is required");
        let home = root.path().join("profile");
        let project = root.path().join("project");
        fs::create_dir(&project).expect("the project must exist outside the private profile");
        Self {
            _root: root,
            home,
            project,
        }
    }

    fn serve(&self) -> Server {
        let endpoint_file = self.home.join("server.json");
        let previous = fs::read(&endpoint_file).ok();
        let mut process = Process(
            Command::new(env!("CARGO_BIN_EXE_dux"))
                .current_dir(&self.project)
                .env("DUX_HOME", &self.home)
                .env("_DUX_INTERNAL_SERVER", "1")
                .stdin(Stdio::null())
                .spawn()
                .expect("a private orchestration server must launch"),
        );
        let deadline = Instant::now() + TIMEOUT;
        loop {
            if let Ok(bytes) = fs::read(&endpoint_file)
                && previous.as_ref() != Some(&bytes)
            {
                let server = Server {
                    _process: process,
                    endpoint: serde_json::from_slice(&bytes)
                        .expect("the server must publish a valid endpoint"),
                    agent: common::agent(Duration::from_secs(30)),
                };
                server.get("health").expect_status(200);
                return server;
            }
            assert!(
                process
                    .0
                    .try_wait()
                    .expect("inspect server startup")
                    .is_none(),
                "the server exited before publishing its endpoint"
            );
            assert!(Instant::now() < deadline, "server startup timed out");
            thread::sleep(POLL);
        }
    }
}

struct Process(Child);

impl Drop for Process {
    fn drop(&mut self) {
        if self
            .0
            .try_wait()
            .expect("inspect the private server")
            .is_none()
        {
            self.0.kill().expect("the private server must stop");
        }
        self.0.wait().expect("the private server must be reaped");
    }
}

struct Server {
    _process: Process,
    endpoint: Endpoint,
    agent: ureq::Agent,
}

struct Reply {
    status: u16,
    body: String,
}

impl Reply {
    fn read(mut response: ureq::http::Response<ureq::Body>) -> Self {
        Self {
            status: response.status().as_u16(),
            body: response
                .body_mut()
                .read_to_string()
                .expect("the local HTTP response must be readable"),
        }
    }

    fn expect_status(&self, status: u16) {
        assert_eq!(self.status, status, "response body: {}", self.body);
    }

    fn json(self) -> Value {
        assert!(
            (200..300).contains(&self.status),
            "HTTP {}: {}",
            self.status,
            self.body
        );
        serde_json::from_str(&self.body).expect("the endpoint must return valid JSON")
    }
}

impl Server {
    fn url(&self, route: &str) -> String {
        format!("http://127.0.0.1:{}/v1/{route}", self.endpoint.port)
    }

    fn get(&self, route: &str) -> Reply {
        Reply::read(
            self.agent
                .get(self.url(route))
                .header("Authorization", format!("Bearer {}", self.endpoint.token))
                .call()
                .expect("the local GET endpoint must respond"),
        )
    }

    fn post(&self, route: &str, body: &Value) -> Reply {
        Reply::read(
            self.agent
                .post(self.url(route))
                .header("Authorization", format!("Bearer {}", self.endpoint.token))
                .send_json(body)
                .expect("the local POST endpoint must respond"),
        )
    }

    fn space(&self, fixture: &Fixture, name: &str) -> i64 {
        integer(
            &self
                .post(
                    "spaces",
                    &json!({"directory": fixture.project, "name": name}),
                )
                .json(),
            "id",
        )
    }

    fn run(&self, id: i64) -> Value {
        self.get(&format!("runs/{id}")).json()
    }

    fn task(&self, space: i64, id: i64) -> Value {
        self.get(&format!("spaces/{space}/tasks/{id}")).json()
    }

    fn settled(&self, space: i64, id: i64) -> Value {
        let deadline = Instant::now() + TIMEOUT;
        loop {
            let task = self.task(space, id);
            if matches!(state(&task), "completed" | "failed" | "cancelled") {
                return task;
            }
            assert!(Instant::now() < deadline, "task did not settle: {task}");
            thread::sleep(POLL);
        }
    }

    fn seed(&self, space: i64, name: &str, source: &str) -> String {
        let run = self
            .post(
                &format!("spaces/{space}/code"),
                &json!({
                    "op": "eval", "request_id": Uuid::new_v4(),
                    "source": source, "input": {"input": {}, "needs": {}},
                }),
            )
            .json();
        let id = integer(&run, "id");
        let deadline = Instant::now() + TIMEOUT;
        loop {
            let run = self.run(id);
            if state(&run) != "generating" {
                assert_eq!(state(&run), "completed", "seed code must succeed: {run}");
                break;
            }
            assert!(Instant::now() < deadline, "seed code did not settle: {run}");
            thread::sleep(POLL);
        }
        let calls = self.get(&format!("spaces/{space}/runs/{id}/calls")).json();
        let from = array(&calls)
            .iter()
            .find(|call| call.get("parent").is_none_or(Value::is_null))
            .and_then(|call| call.get("id"))
            .expect("the completed seed run must expose its root call");
        self.post(
            &format!("spaces/{space}/scripts"),
            &json!({"name": name, "from": from}),
        )
        .json()
        .as_str()
        .expect("saving a script must return its pinned reference")
        .to_owned()
    }

    fn save(&self, space: i64, definition: &Value) -> String {
        self.post(
            &format!("spaces/{space}/workflows"),
            &json!({"request_id": Uuid::new_v4(), "definition": definition}),
        )
        .json()
        .as_str()
        .expect("saving a workflow must return its pinned reference")
        .to_owned()
    }

    fn start(&self, space: i64, reference: &str, request_id: Uuid, input: &Value) -> Value {
        let task = self
            .post(
                &format!("spaces/{space}/workflows/{reference}/runs"),
                &json!({"request_id": request_id, "input": input}),
            )
            .json();
        assert!(integer(&task, "id") > 0, "tasks must expose a numeric ID");
        assert!(
            integer(&task, "revision") >= 0,
            "task revisions cannot be negative"
        );
        assert!(!state(&task).is_empty());
        assert!(
            task.get("goal").and_then(Value::as_str).is_some(),
            "tasks must expose a string goal: {task}"
        );
        task
    }

    fn history(&self, space: i64, id: i64) -> Value {
        self.get(&format!("spaces/{space}/tasks/{id}/history?after=0"))
            .json()
    }

    fn approval(&self, space: i64, id: i64, step_id: &str) -> (Value, Value) {
        let deadline = Instant::now() + TIMEOUT;
        loop {
            let task = self.task(space, id);
            assert!(
                !matches!(state(&task), "completed" | "failed" | "cancelled"),
                "the task must wait for an effect approval: {task}"
            );
            if let Some(run_id) = step(&task, step_id).get("run_id").and_then(Value::as_i64) {
                let run = self.run(run_id);
                if state(&run) == "awaiting_approval" {
                    return (self.task(space, id), run);
                }
            }
            assert!(
                Instant::now() < deadline,
                "step never requested approval: {task}"
            );
            thread::sleep(POLL);
        }
    }

    fn assert_result(&self, space: i64, task: &Value, step_id: &str, expected: &Value) -> i64 {
        let step = step(task, step_id);
        assert_eq!(state(step), "completed", "{step}");
        let run_id = integer(step, "run_id");
        assert_eq!(state(&self.run(run_id)), "completed");
        let calls = self
            .get(&format!("spaces/{space}/runs/{run_id}/calls"))
            .json();
        assert!(
            array(&calls)
                .iter()
                .any(|call| call.get("result") == Some(expected)),
            "step {step_id} must return {expected}, got {calls}"
        );
        run_id
    }
}

fn integer(value: &Value, field: &str) -> i64 {
    value
        .get(field)
        .and_then(Value::as_i64)
        .expect("the public response must contain the requested integer field")
}

fn state(value: &Value) -> &str {
    value
        .get("state")
        .and_then(Value::as_str)
        .expect("the public response must expose its state")
}

fn array(value: &Value) -> &[Value] {
    value
        .as_array()
        .expect("the public response must contain an array")
}

fn step<'a>(task: &'a Value, id: &str) -> &'a Value {
    array(task.get("steps").expect("tasks must expose their steps"))
        .iter()
        .find(|step| step.get("id").and_then(Value::as_str) == Some(id))
        .expect("the task must contain the requested workflow step")
}

fn definition(name: &str, steps: Value) -> Value {
    json!({"schemaVersion": 1, "name": name, "steps": steps})
}

fn one_step(name: &str, script: &str) -> Value {
    definition(
        name,
        json!([{"id": "first", "needs": [], "script": script}]),
    )
}

fn assert_history(history: &Value) {
    let events = array(
        history
            .get("events")
            .expect("task history must expose events"),
    );
    assert!(!events.is_empty(), "a task must have committed history");
    let mut ids = HashSet::new();
    let mut previous = None;
    for event in events {
        let seq = integer(event, "seq");
        assert!(
            previous.is_none_or(|previous| seq > previous),
            "history sequence must increase: {history}"
        );
        previous = Some(seq);
        assert!(
            ids.insert(
                event
                    .get("id")
                    .expect("history events must have IDs")
                    .to_string()
            ),
            "history event IDs must be unique: {history}"
        );
        assert!(
            event
                .get("type")
                .and_then(Value::as_str)
                .is_some_and(|kind| !kind.is_empty()),
            "history events must expose their type: {event}"
        );
    }
    assert!(
        history
            .get("next_after")
            .is_none_or(|cursor| cursor.is_null() || cursor.is_i64()),
        "history cursors must be numeric: {history}"
    );
}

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

#[test]
fn cancelling_an_approval_waiting_step_retires_its_effect_and_is_durable_on_retry() {
    let fixture = Fixture::new();
    let server = fixture.serve();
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
