#![cfg(test)]
#![cfg(target_os = "linux")]

#[path = "../common/mod.rs"]
mod common;

#[path = "../common/fixture.rs"]
mod fixture;

use common::server::{Process, launch};
use dux_client::Client;
use dux_local::Endpoint;
use dux_protocol::{Control, Decision, Run, RunId, Status, Steer};
use fixture::Fixture;
use serde_json::{Value, json};
use std::{
    fs,
    path::Path,
    process::Command,
    sync::Barrier,
    thread,
    time::{Duration, Instant},
};
use uuid::Uuid;

const TIMEOUT: Duration = Duration::from_secs(15);

impl Fixture {
    fn serve(&self) -> Server {
        let mut command = Command::new(env!("CARGO_BIN_EXE_dux"));
        let adapters = self._root.path().join("adapters");
        if adapters.exists() {
            command.env("PATH", adapters);
        }

        command.current_dir(&self.project);
        let (process, endpoint) = launch(&self.home, command, TIMEOUT, Duration::from_millis(25));
        let client = Client::discover(&self.home).expect("the server must be discoverable");
        client.health().expect("the private server must be ready");
        // These tests cover the decisions a user makes. Auto mode has its own tests.
        client
            .set_approvals(dux_protocol::Approvals::Ask)
            .expect("ask before effects");
        Server {
            _process: process,
            endpoint,
            client,
        }
    }
}

struct Server {
    _process: Process,
    endpoint: Endpoint,
    client: Client,
}

fn agent() -> ureq::Agent {
    common::agent(TIMEOUT)
}

impl Server {
    fn space(&self, fixture: &Fixture, name: &str) -> i64 {
        self.client
            .open_space(&fixture.project, name)
            .expect("the private project space must open")
            .id
    }

    fn url(&self, space: i64) -> String {
        format!(
            "http://127.0.0.1:{}/v1/spaces/{space}/code",
            self.endpoint.port
        )
    }

    fn eval(&self, space: i64, request_id: Uuid, source: &str, input: Value) -> Run {
        let mut response = agent()
            .post(self.url(space))
            .header("Authorization", format!("Bearer {}", self.endpoint.token))
            .send_json(json!({
                "op": "eval",
                "request_id": request_id,
                "source": source,
                "input": input,
            }))
            .expect("the code endpoint must respond");
        assert!(response.status().is_success(), "{}", response.status());
        let run: Run = response
            .body_mut()
            .read_json()
            .expect("code must return a protocol run");
        assert!(run.chat.is_some(), "code runs must expose their attempt");
        run
    }

    fn settled(&self, id: RunId) -> Run {
        let deadline = Instant::now() + TIMEOUT;
        loop {
            let run = self
                .client
                .show(id)
                .expect("the code run must remain readable");
            if run.status != Status::Generating {
                return run;
            }
            assert!(
                Instant::now() < deadline,
                "code run {id} did not settle: {run:?}"
            );
            thread::sleep(Duration::from_millis(25));
        }
    }
}

fn decision(run: &Run) -> Decision {
    assert!(
        matches!(run.status, Status::AwaitingApproval { .. }),
        "{run:?}"
    );
    let approval = match run.status {
        Status::AwaitingApproval { approval } => Some(approval),
        _ => None,
    }
    .expect("an effect must have a pending approval token");
    Decision {
        approval,
        allow: true,
    }
}

fn attempt(run: &Run) -> Uuid {
    run.chat
        .as_ref()
        .expect("code must expose a chat attempt")
        .attempt_id
}

fn answer(run: &Run) -> Value {
    assert_eq!(run.status, Status::Completed, "{run:?}");
    serde_json::from_str(
        run.chat
            .as_ref()
            .expect("completed code must have a chat")
            .answer(),
    )
    .expect("completed code must return a JSON result")
}

const SHELL: &str = "await shell.exec('printf x >> executions.txt'); return {done: true};";

mod approvals;
mod effects;
mod files;
mod scripts;
