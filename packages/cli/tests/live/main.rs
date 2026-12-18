#![cfg(test)]

#[path = "../common/mod.rs"]
mod common;

use common::server::Process;
use dux_client::Client;
use dux_local::Endpoint;
use dux_protocol::{Run, RunId, Start, Status};
use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader},
    path::Path,
    process::Command,
    thread,
    time::{Duration, Instant},
};
use uuid::Uuid;

fn client(home: &Path) -> Client {
    Client::discover(home).expect("a running server must be discoverable")
}

fn start(home: &Path, workflow: &str, task: &str) -> Run {
    client(home)
        .start(Start {
            request_id: Uuid::new_v4(),
            workflow: workflow.into(),
            task: task.into(),
        })
        .expect("the server must accept a new run")
}

fn dux(home: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_dux"));
    command.env("DUX_HOME", home);
    command
}

fn cli(home: &Path, args: &[&str]) -> String {
    let output = dux(home)
        .args(args)
        .output()
        .expect("account command must run");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).expect("account output should be readable")
}

impl Process {
    fn expect_success(&mut self) {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(status) = self.0.try_wait().expect("check the process exit") {
                assert!(status.success(), "{status}");
                return;
            }
            assert!(Instant::now() < deadline, "process did not exit");
            thread::sleep(Duration::from_millis(20));
        }
    }
}

fn serve(home: &Path) -> (Process, Endpoint) {
    common::server::launch(
        home,
        dux(home),
        Duration::from_secs(5),
        Duration::from_millis(20),
    )
}

fn agent() -> ureq::Agent {
    common::agent(Duration::from_secs(12))
}

fn events(endpoint: &Endpoint, route: &str) -> impl Iterator<Item = Value> {
    let response = agent()
        .get(format!("http://127.0.0.1:{}/v1/{route}", endpoint.port))
        .header("Authorization", format!("Bearer {}", endpoint.token))
        .call()
        .expect("the event stream must open");
    assert_eq!(response.status(), 200);
    BufReader::new(response.into_body().into_reader())
        .lines()
        .filter_map(|line| {
            let line = line.expect("the connection must stay open");
            line.strip_prefix("data:")
                .map(|data| serde_json::from_str(data).expect("valid JSON snapshot"))
        })
}

mod account;
mod devices;
mod personal;
mod recovery;
mod spaces;
#[cfg(target_os = "linux")]
mod terminal;
