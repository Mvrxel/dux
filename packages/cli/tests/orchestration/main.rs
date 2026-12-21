#![cfg(test)]
#![cfg(target_os = "linux")]

#[path = "../common/mod.rs"]
mod common;

#[path = "../common/fixture.rs"]
mod fixture;

use common::server::{Process, launch};
use dux_local::Endpoint;
use fixture::Fixture;
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};
use uuid::Uuid;

const TIMEOUT: Duration = Duration::from_secs(60);
const POLL: Duration = Duration::from_millis(50);
const ECHO: &str = "return {input: input.input, needs: input.needs};";

impl Fixture {
    fn serve(&self) -> Server {
        let mut command = Command::new(env!("CARGO_BIN_EXE_dux"));
        command.current_dir(&self.project).stdin(Stdio::null());
        let (process, endpoint) = launch(&self.home, command, TIMEOUT, POLL);
        let server = Server {
            _process: process,
            endpoint,
            agent: common::agent(Duration::from_secs(30)),
        };
        server.get("health").expect_status(200);
        server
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

    /// Stops before each effect. New profiles run without approvals.
    fn ask(&self) {
        Reply::read(
            self.agent
                .put(self.url("profile/approvals"))
                .header("Authorization", format!("Bearer {}", self.endpoint.token))
                .send_json(json!({"approvals": "ask"}))
                .expect("the approvals setting must respond"),
        )
        .expect_status(200);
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

mod tasks;
mod workflows;
