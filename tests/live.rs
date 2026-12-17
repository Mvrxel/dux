#![cfg(test)]

use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader},
    path::Path,
    process::{Child, Command},
    thread,
    time::{Duration, Instant},
};
use uuid::Uuid;

#[derive(Deserialize)]
struct Endpoint {
    port: u16,
    token: Uuid,
}

fn dux(home: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_dux"));
    command.env("DUX_HOME", home).env_remove("DUX_WORKFLOW");
    command
}

fn cli(home: &Path, args: &[&str]) -> String {
    let output = dux(home).args(args).output().expect("CLI must run");
    assert!(
        output.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).expect("CLI output must be UTF-8")
}

struct Server(Child);

impl Drop for Server {
    fn drop(&mut self) {
        self.0.kill().expect("test server must stop");
        self.0.wait().expect("test server must be reaped");
    }
}

fn serve(home: &Path) -> (Server, Endpoint) {
    let file = home.join("server.json");
    let previous = fs::read(&file).ok();
    let mut server = Server(dux(home).arg("serve").spawn().expect("server must launch"));
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Ok(data) = fs::read(&file)
            && previous.as_ref() != Some(&data)
        {
            return (
                server,
                serde_json::from_slice(&data).expect("valid endpoint"),
            );
        }
        assert!(server.0.try_wait().expect("can inspect server").is_none());
        assert!(Instant::now() < deadline, "server did not start");
        thread::sleep(Duration::from_millis(20));
    }
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .proxy(None)
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(12)))
        .build()
        .into()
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
    let output = cli(&home, &["start", "Recover; Write tests"]);
    assert!(output.contains("#1"));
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
    assert!(
        !dux(&home)
            .args(["export", "1"])
            .output()
            .expect("CLI must run")
            .status
            .success()
    );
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
    assert!(cli(&home, &["approve", "1"]).contains("Approved"));
    assert_eq!(decide(approval, false), 409);
    let final_run = feed.next().expect("a second client must see the approval");
    assert_eq!(final_run.get("state"), Some(&json!("approved")));
    assert_eq!(final_run.get("draft"), pending.get("draft"));
    assert_eq!(events(&endpoint, "runs/1/events").next(), Some(final_run));
    let note = cli(&home, &["export", "1"]);
    assert_eq!(
        note,
        "# Recover\n\n- [ ] Write tests\n- [ ] Verify the result and record the evidence.\n"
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
fn solo_can_be_selected_by_configuration_and_a_rejection_blocks_export() {
    let root = tempfile::tempdir().expect("test directory");
    let home = root.path().join("profile");
    let (_server, endpoint) = serve(&home);
    assert!(
        dux(&home)
            .env("DUX_WORKFLOW", "solo")
            .args(["start", "Work"])
            .output()
            .expect("CLI must start")
            .status
            .success()
    );
    let mut feed = events(&endpoint, "runs/1/events");
    let pending = feed
        .find(|run| run.get("state") == Some(&json!("awaiting_approval")))
        .expect("solo must wait for approval");
    assert_eq!(pending.get("workflow"), Some(&json!("solo")));
    assert!(cli(&home, &["reject", "1"]).contains("Rejected"));
    assert!(
        !dux(&home)
            .args(["export", "1"])
            .output()
            .expect("CLI must run")
            .status
            .success()
    );
}

#[test]
fn concurrent_auto_start_uses_one_server_and_stop_preserves_both_runs() {
    let root = tempfile::tempdir().expect("test directory");
    let home = root.path().join("profile");
    thread::scope(|scope| {
        let first = scope.spawn(|| cli(&home, &["start", "First"]));
        let second = cli(&home, &["start", "Second"]);
        assert_ne!(first.join().expect("start must succeed"), second);
    });
    cli(&home, &["stop"]);
    assert!(!home.join("server.json").exists());
    assert_eq!(
        fs::read_to_string(home.join("server.log")).expect("read startup log"),
        ""
    );
    let (_server, _endpoint) = serve(&home);
    let runs = cli(&home, &["show", "1"]) + &cli(&home, &["show", "2"]);
    assert!(runs.contains("First") && runs.contains("Second"));
}
