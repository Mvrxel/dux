#![cfg(test)]

mod common;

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
            .arg("--tui")
            .args(args)
            .stdin(peer.try_clone().expect("the terminal must accept input"))
            .stdout(peer)
            .spawn()
            .expect("the terminal client must launch"),
    );

    let deadline = Instant::now() + Duration::from_secs(8);
    let mut screen = Vec::new();
    let mut output = (&mut terminal).take(64 * 1024);
    let prompt = b"What should we work on?";
    while !screen.windows(prompt.len()).any(|bytes| bytes == prompt) {
        assert!(Instant::now() < deadline, "client did not connect");
        match output.read_to_end(&mut screen) {
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(20));
            }
            result => {
                result.expect("read the terminal");
                assert!(
                    output.limit() > 0,
                    "client never displayed the welcome prompt"
                );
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
    let login = project.join("login");
    fs::create_dir(&login).expect("a directory can have the same name as a command");
    open_terminal(&home, &project, &["./login"], &login);
    open_terminal(&home, &project, &["--", "login"], &login);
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

#[test]
fn chatgpt_login_is_private_and_only_the_current_callback_can_finish() {
    use dux_protocol::Account;

    let root = tempfile::tempdir().expect("test directory");
    let home = root.path().join("profile");
    let (server, endpoint) = serve(&home);
    let agent = agent();
    for route in ["status", "models"] {
        let response = agent
            .get(format!(
                "http://127.0.0.1:{}/v1/chatgpt/{route}",
                endpoint.port
            ))
            .call()
            .expect("server should respond");
        assert_eq!(response.status(), 401);
    }
    for route in ["login", "logout"] {
        let response = agent
            .post(format!(
                "http://127.0.0.1:{}/v1/chatgpt/{route}",
                endpoint.port
            ))
            .send_empty()
            .expect("server should respond");
        assert_eq!(response.status(), 401);
    }
    assert!(cli(&home, &["status"]).contains("Signed out"));
    let client = Client::discover(&home).expect("live client");
    assert!(client.models().is_err());
    let first = client.login().expect("begin browser login");
    let second = client.login().expect("replace previous attempt");
    assert!(client.login_result(first.id).is_err());
    assert!(client.cancel_login(first.id).is_err());
    assert_eq!(
        client
            .login_result(second.id)
            .expect("second login remains active"),
        None
    );
    let params = |url: &str| {
        let (_, query) = url.split_once('?').expect("OAuth parameters");
        form_urlencoded::parse(query.as_bytes())
            .into_owned()
            .collect::<std::collections::HashMap<_, _>>()
    };
    let args = params(&second.url);
    let get = |key| args.get(key).expect("required OAuth parameter");
    assert_eq!(get("client_id"), "dynamic_agent_client");
    assert_eq!(get("agent_name_hint"), "dux");
    assert_eq!(get("code_challenge_method"), "S256");
    assert!(get("scope").contains("chatgpt.tokens.use.direct"));
    let redirect = get("redirect_uri");
    assert!(redirect.starts_with("http://127.0.0.1:"));
    assert!(redirect.ends_with("/auth/callback"));
    let state = get("state");
    let stale = format!("{redirect}?state=earlier&error=access_denied");
    assert_eq!(
        agent
            .get(&stale)
            .call()
            .expect("wrong state should fail")
            .status(),
        400
    );
    assert!(
        client
            .submit_redirect(
                second.id,
                format!("https://example.com/?state={state}&code=fake")
            )
            .is_err()
    );
    assert_eq!(
        client
            .login_result(second.id)
            .expect("invalid callbacks must not consume login"),
        None
    );
    let denied = format!("{redirect}?state={state}&error=access_denied");
    assert_eq!(
        agent.get(&denied).call().expect("browser denial").status(),
        400
    );
    let error = client
        .login_result(second.id)
        .expect_err("denial must reach the waiting client");
    assert!(error.to_string().contains("declined"));
    assert_eq!(
        client.account().expect("current status"),
        Account::SignedOut
    );
    let third = client.login().expect("can retry login");
    assert!(cli(&home, &["logout"]).contains("Signed out"));
    assert!(client.login_result(third.id).is_err());
    drop(server);
    let (_server, _) = serve(&home);
    let client = Client::discover(&home).expect("server restarted");
    let next = client.login().expect("fresh login after restart");
    let fresh = params(&next.url);
    assert_eq!(
        fresh.get("ext_agent_host_id"),
        Some(get("ext_agent_host_id"))
    );
    for param in ["state", "nonce", "code_challenge"] {
        assert_ne!(fresh.get(param), Some(get(param)));
    }
    client.cancel_login(next.id).expect("cancel pending login");
    assert!(client.login_result(next.id).is_err());
}

#[test]
fn cli_login_accepts_cancellation_on_stdin() {
    use std::io::Write;
    use std::process::Stdio;

    let root = tempfile::tempdir().expect("test directory");
    let home = root.path().join("profile");
    let (_server, _) = serve(&home);
    let mut child = dux(&home)
        .args(["login", "--no-browser"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("CLI should prompt for sign-in");
    child
        .stdin
        .take()
        .expect("CLI input")
        .write_all(b"cancel\n")
        .expect("cancel command");
    let output = child.wait_with_output().expect("prompt should finish");
    assert!(
        String::from_utf8_lossy(&output.stdout)
            .contains("https://auth.openai.com/api/accounts/authorize?")
    );
    assert!(String::from_utf8_lossy(&output.stderr).contains("cancelled"));
    assert!(!output.status.success());
}

#[test]
fn spaces_recover_steering_and_activity_without_crossing_folder_or_task_boundaries() {
    use dux_protocol::{ActivityKind, Decision, Steer};

    let root = tempfile::tempdir().expect("project");
    let other = root.path().join("other");
    fs::create_dir(&other).expect("second directory");
    let home = root.path().join("profile");
    let (server, endpoint) = serve(&home);
    let first = client(&home);
    let second = client(&home);
    let space = first
        .open_space(root.path(), "default")
        .expect("default space");
    assert_eq!(
        second
            .open_space(&other.join(".."), "default")
            .expect("alias"),
        space
    );
    let qa = first
        .open_space(root.path(), "qa")
        .expect("independent named space");
    let other_space = first
        .open_space(&other, "default")
        .expect("separate directory");
    assert_ne!(space, other_space);
    assert!(first.open_space(root.path(), "a/b").is_err());
    let route = format!("spaces/{}/events", space.id);
    let response = agent()
        .get(format!("http://127.0.0.1:{}/v1/{route}", endpoint.port))
        .call()
        .expect("server must respond");
    assert_eq!(response.status(), 401);
    let mut feed = events(&endpoint, &route);
    let empty = feed.next().expect("initial snapshot");
    assert_eq!(empty.get("entries"), Some(&json!([])));
    assert_eq!(empty.get("names"), Some(&json!(["default", "qa"])));
    let request_id = Uuid::new_v4();
    let task = || Start {
        request_id,
        task: "Recover login".into(),
        workflow: "solo".into(),
    };
    let run = second.start_in(space.id, task()).expect("accept once");
    assert_eq!(
        first
            .start_in(space.id, task())
            .expect("reconnect retry")
            .id,
        run.id
    );
    assert!(first.start_in(qa.id, task()).is_err());
    let ready = feed
        .find(|s| {
            s.pointer("/entries/0/run/state").and_then(Value::as_str) == Some("awaiting_approval")
        })
        .expect("handoff should be ready");
    let old = serde_json::from_value(
        ready
            .pointer("/entries/0/run/approval")
            .expect("pending approval")
            .clone(),
    )
    .expect("approval token");
    let key = Uuid::new_v4();
    let follow_up = || Steer {
        request_id: key,
        text: "Check Safari".into(),
    };
    assert!(first.steer(qa.id, run.id, follow_up()).is_err());
    assert!(first.space(other_space.id, Some(run.id)).is_err());
    second
        .steer(space.id, run.id, follow_up())
        .expect("steer the existing run");
    drop(feed);
    drop(server);
    let (_restarted, endpoint) = serve(&home);
    let live = client(&home);
    assert_eq!(
        live.open_space(root.path(), "default").expect("re-open"),
        space
    );
    live.steer(space.id, run.id, follow_up())
        .expect("safe retry after lost reply");
    assert!(
        live.steer(
            space.id,
            run.id,
            Steer {
                request_id: key,
                text: "Other".into()
            }
        )
        .is_err()
    );
    let mut feed = events(&endpoint, &route);
    let new = feed
        .find(|s| {
            s.pointer("/entries/0/run/state").and_then(Value::as_str) == Some("awaiting_approval")
        })
        .expect("replacement draft");
    assert_ne!(
        new.pointer("/entries/0/run/approval")
            .expect("new approval"),
        &json!(old)
    );
    assert!(
        live.answer(
            run.id,
            Decision {
                approval: old,
                allow: true
            }
        )
        .is_err()
    );
    live.decide(run.id, true)
        .expect("approve corrected handoff");
    assert_eq!(
        live.export(run.id).expect("approved export"),
        "# Recover login\n\n- [ ] Check Safari"
    );
    assert!(
        live.steer(
            space.id,
            run.id,
            Steer {
                request_id: Uuid::new_v4(),
                text: "Too late".into()
            }
        )
        .is_err()
    );
    let page = live.space(space.id, None).expect("current conversation");
    assert_eq!(page.entries.len(), 1);
    let activity = &page.entries.first().expect("first task").activity;
    assert!(
        activity
            .windows(2)
            .all(|pair| matches!(pair,[a,b] if a.id<b.id && a.at<=b.at))
    );
    assert_eq!(
        activity.iter().map(|event| event.kind).collect::<Vec<_>>(),
        [
            ActivityKind::Started,
            ActivityKind::Drafted,
            ActivityKind::ApprovalRequested,
            ActivityKind::Steered,
            ActivityKind::Drafted,
            ActivityKind::ApprovalRequested,
            ActivityKind::Approved
        ]
    );
    assert!(live.space(qa.id, None).expect("qa").entries.is_empty());
    let unrelated = live.space(other_space.id, None).expect("other");
    assert_eq!(unrelated.names, ["default"]);
    assert!(unrelated.entries.is_empty());
}

#[test]
fn history_can_be_paged_and_an_older_task_can_be_followed_while_new_work_arrives() {
    use dux_protocol::SPACE_PAGE;
    let root = tempfile::tempdir().expect("project");
    let home = root.path().join("profile");
    let (_server, endpoint) = serve(&home);
    let client = client(&home);
    let space = client
        .open_space(root.path(), "development")
        .expect("named space")
        .id;
    let add = |task: &str| {
        client
            .start_in(
                space,
                Start {
                    request_id: Uuid::new_v4(),
                    task: task.into(),
                    workflow: "solo".into(),
                },
            )
            .expect("start task")
            .id
    };
    let first = add("First");
    let second = add("Second");
    for _ in 1..SPACE_PAGE {
        add("Other");
    }
    let page = client.space(space, None).expect("latest page");
    assert_eq!(page.entries.len(), SPACE_PAGE);
    assert_eq!(page.previous, Some(first));
    assert_eq!(page.next, None);
    let older = client.space(space, page.previous).expect("oldest");
    assert_eq!(older.entries.len(), 1);
    assert_eq!(older.next, Some(second));
    assert_eq!(older.previous, None);
    let focused = format!("spaces/{space}/events?focus={first}");
    let mut feed = events(&endpoint, &focused);
    assert_eq!(
        feed.next()
            .expect("specific task")
            .pointer("/entries/0/run/task"),
        Some(&json!("First"))
    );
    add("Newest");
    let newest = client.space(space, None).expect("latest page");
    assert_eq!(
        newest.entries.last().expect("most recent").run.task,
        "Newest"
    );
    assert_eq!(
        client
            .space(space, Some(first))
            .expect("anchored")
            .entries
            .last()
            .expect("earliest")
            .run
            .id,
        first
    );
}

#[test]
fn live_requires_authentication_and_negotiates_the_protocol_before_subscribing() {
    let root = tempfile::tempdir().expect("private directory");
    let home = root.path().join("profile");
    let (_server, endpoint) = serve(&home);
    let local = client(&home);
    let view: dux_protocol::live::View =
        serde_json::from_str(&cli(&home, &["live", "--space", "news"])).expect("CLI public view");
    assert_eq!(view, local.live(view.focus).expect("subscribe").into_view());
    assert!(view.history.is_empty());
    assert!(local.timeline(view.focus, 0).is_err());
    let request = |path: &str, token: Uuid, protocol: &str| {
        agent()
            .get(format!("http://127.0.0.1:{}/v1/{path}", endpoint.port))
            .header("Authorization", format!("Bearer {token}"))
            .header("Connection", "Upgrade")
            .header("Upgrade", "websocket")
            .header("Sec-WebSocket-Version", "13")
            .header("Sec-WebSocket-Key", "dGhlIHNhbXBsZSBub25jZQ==")
            .header("Sec-WebSocket-Protocol", protocol)
            .call()
            .expect("server must answer the handshake")
            .status()
    };
    let protocol = dux_protocol::live::PROTOCOL;
    for path in ["live?focus=1", "home?focus=1", "spaces/1/timeline?before=2"] {
        assert_eq!(request(path, Uuid::new_v4(), protocol), 401);
    }
    assert_eq!(request("live?focus=1", endpoint.token, "unknown"), 400);
    assert_eq!(
        request("live?focus=1&after=0", endpoint.token, protocol),
        400
    );
    assert_eq!(request("live?focus=999", endpoint.token, protocol), 404);
}
