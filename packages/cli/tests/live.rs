#![cfg(test)]

use dux_client::Client;
use dux_local::Endpoint;
use dux_protocol::{Run, RunId, Start, Status};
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

struct Process(Child);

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

impl Drop for Process {
    fn drop(&mut self) {
        self.0.kill().expect("test process must stop");
        self.0.wait().expect("test process must be reaped");
    }
}

fn serve(home: &Path) -> (Process, Endpoint) {
    let file = home.join("server.json");
    let previous = fs::read(&file).ok();
    let mut server = Process(
        dux(home)
            .env("_DUX_INTERNAL_SERVER", "1")
            .spawn()
            .expect("server must launch"),
    );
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

#[cfg(target_os = "linux")]
fn open_terminal(home: &Path, cwd: &Path, args: &[&str], expected: &Path) {
    use rustix::{
        fs::{OFlags, fcntl_setfl},
        pty::{self, OpenptFlags},
        termios::{Winsize, tcsetwinsize},
    };
    use std::io::{self, Read, Write};

    let flags = OpenptFlags::RDWR | OpenptFlags::NOCTTY | OpenptFlags::CLOEXEC;
    let mut terminal = fs::File::from(pty::openpt(flags).expect("a test terminal is required"));
    pty::unlockpt(&terminal).expect("the terminal must be accessible");
    let peer = pty::ioctl_tiocgptpeer(&terminal, flags).expect("open the terminal for dux");
    tcsetwinsize(
        &peer,
        Winsize {
            ws_row: 24,
            ws_col: 80,
            ws_xpixel: 0,
            ws_ypixel: 0,
        },
    )
    .expect("set the test terminal size");
    fcntl_setfl(&terminal, OFlags::NONBLOCK).expect("terminal reads must honor the deadline");
    let mut client = Process(
        dux(home)
            .current_dir(cwd)
            .args(args)
            .stdin(peer.try_clone().expect("the terminal must accept input"))
            .stdout(peer)
            .spawn()
            .expect("the terminal client must launch"),
    );

    let deadline = Instant::now() + Duration::from_secs(8);
    let mut screen = Vec::new();
    let mut output = (&mut terminal).take(64 * 1024);
    while !screen.windows(4).any(|bytes| bytes == b"Live") {
        assert!(Instant::now() < deadline, "client did not connect");
        match output.read_to_end(&mut screen) {
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(20));
            }
            result => {
                result.expect("read the terminal");
                assert!(output.limit() > 0, "client never displayed its live status");
            }
        }
    }
    let path =
        fs::read_link(format!("/proc/{}/cwd", client.0.id())).expect("inspect the open directory");
    assert_eq!(path, expected);
    terminal
        .write_all(b"\x03")
        .expect("the client must accept quit");
    client.expect_success();
}

#[cfg(target_os = "linux")]
#[test]
fn concurrent_launches_open_their_own_directories_and_share_one_server() {
    let root = tempfile::tempdir().expect("test directory");
    let home = root.path().join("profile");
    let project = root.path().join("my project");
    let nested = project.join("serve");
    fs::create_dir_all(&nested).expect("test project must exist");
    thread::scope(|scope| {
        scope.spawn(|| open_terminal(&home, &project, &[], &project));
        open_terminal(&home, &project, &["serve"], &nested);
    });
    client(&home)
        .stop(&home)
        .expect("the shared server should stop");
    assert_eq!(
        fs::read_to_string(home.join("server.log")).expect("read startup log"),
        ""
    );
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
