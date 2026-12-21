mod live;
mod main;
mod workspace;
use axum::{
    Json, Router,
    body::Body,
    http::{HeaderMap, StatusCode},
    response::IntoResponse,
    routing::post,
};
use dux_client::Client;
use dux_protocol::{Control, Prompt, Run, RunId, Status, Steer};
use futures_util::stream;
use serde_json::{Value, json};
use std::{
    convert::Infallible,
    fs,
    path::Path,
    sync::mpsc,
    thread,
    time::{Duration, Instant, SystemTime},
};
use tokio::{net::TcpListener, sync::mpsc as channel};
use uuid::Uuid;

const WAIT: Duration = Duration::from_secs(5);
const HELLO: &str = "event: response.output_text.delta\r\ndata: {\"type\":\"response.output_text.delta\",\"delta\":\"Hello\"}\r\n\r\n";
const DONE: &str = "data: {\"type\":\"response.output_text.delta\",\"delta\":\" world\"}\n\ndata: {\"type\":\"response.completed\",\"response\":{\"usage\":{\"input_tokens\":42,\"output_tokens\":2}}}\n\n";

/// Reasoning the model service does not accept back.
const REFUSED_REASONING: &str = "expired-reasoning";

struct Request {
    body: Value,
    /// The name ChatGPT finds the conversation by.
    session: String,
    output: channel::Sender<&'static str>,
}

async fn fixture(test: impl FnOnce(&Path, mpsc::Receiver<Request>) + Send + 'static) {
    restarting_fixture(|home, requests, _| test(home, requests)).await;
}

async fn restarting_fixture(
    test: impl FnOnce(&Path, mpsc::Receiver<Request>, channel::Sender<()>) + Send + 'static,
) {
    let (restart, mut restarts) = channel::channel::<()>(1);
    let (send, requests) = mpsc::sync_channel(16);
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("test listener");
    let url = format!(
        "http://{}/responses",
        listener.local_addr().expect("assigned address")
    );
    let mock = Router::new().route(
        "/responses",
        post(
            move |headers: HeaderMap, Json(body): Json<Value>| async move {
                assert_eq!(
                    headers.get("authorization").expect("bearer credential"),
                    "Bearer example"
                );
                if body.to_string().contains(REFUSED_REASONING) {
                    return StatusCode::BAD_REQUEST.into_response();
                }
                let (output, rx) = channel::channel::<&'static str>(8);
                let session = headers.get("session-id").expect("session name");
                let session = session.to_str().expect("text").to_owned();
                send.try_send(Request {
                    body,
                    session,
                    output,
                })
                .expect("request captured");
                Body::from_stream(stream::unfold(rx, |mut rx| async move {
                    rx.recv().await.map(|s| (Ok::<_, Infallible>(s), rx))
                }))
                .into_response()
            },
        ),
    );
    let service = tokio::spawn(async move {
        axum::serve(listener, mock).await.expect("fixture server");
    });
    let mut profile_dir = tempfile::Builder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        profile_dir.permissions(fs::Permissions::from_mode(0o700));
    }
    let home = profile_dir.tempdir().expect("private profile");
    let profile = json!({
        "host": Uuid::new_v4(),
        "registration": {
            "client": "test",
            "subject": "local",
            "session": {
                "access": "example",
                "refresh": "private",
                "plan_enabled": true,
                "expires": SystemTime::now() + Duration::from_secs(3600)
            }
        }
    });
    fs::write(home.path().join("chatgpt.json"), profile.to_string()).expect("fixture account");
    let path = home.path().to_owned();
    let server = tokio::spawn(async move {
        loop {
            crate::run_server(&path, url.clone())
                .await
                .expect("local dux server");
            if restarts.recv().await.is_none() {
                break;
            }
        }
    });
    tokio::task::spawn_blocking(move || {
        let start = Instant::now();
        while !home.path().join("server.json").exists() {
            assert!(start.elapsed() < WAIT, "dux did not publish its address");
            thread::sleep(Duration::from_millis(10));
        }
        test(home.path(), requests, restart);
        Client::discover(home.path())
            .expect("reconnect to stop")
            .stop(home.path())
            .expect("stop server");
    })
    .await
    .expect("client scenario");
    server.await.expect("clean server shutdown");
    service.abort();
}

/// Connects to a server that stops for a decision before each effect.
#[cfg(target_os = "linux")]
fn asking(home: &Path) -> Client {
    let client = Client::discover(home).expect("connect");
    client
        .set_approvals(dux_protocol::Approvals::Ask)
        .expect("ask before effects");
    client
}

/// Stops the server and connects to the one that takes its place.
fn rerun(client: &Client, home: &Path, restart: &channel::Sender<()>) -> Client {
    client.stop(home).expect("stop the server");
    restart.blocking_send(()).expect("start the next server");
    let start = Instant::now();
    while !home.join("server.json").exists() {
        assert!(start.elapsed() < WAIT, "restart timed out");
        thread::sleep(Duration::from_millis(10));
    }
    Client::discover(home).expect("the next server")
}

fn wait(client: &Client, id: RunId, matches: impl Fn(&Run) -> bool) -> Run {
    let start = Instant::now();
    loop {
        let run = client.show(id).expect("fetch saved state");
        if matches(&run) {
            return run;
        }
        assert!(start.elapsed() < WAIT, "unexpected state: {run:?}");
        thread::sleep(Duration::from_millis(10));
    }
}

/// Sends a message whose responder hands the work over, and returns the coordinator's run.
#[cfg(target_os = "linux")]
fn delegate(
    client: &Client,
    requests: &mpsc::Receiver<Request>,
    space: i64,
    text: &str,
) -> (RunId, Request) {
    const HAND_OVER: &str = r#"data: {"type":"response.completed","response":{"output":[{"type":"custom_tool_call","name":"code","namespace":"dux","status":"completed","call_id":"create","input":"await tasks.create({goal:'Do the work'}); return chat.reply('On it.')"}]}}

"#;
    let run = client
        .chat(space)
        .send(&Prompt::new("test", text))
        .expect("send");
    requests
        .recv_timeout(WAIT)
        .expect("responder")
        .output
        .blocking_send(HAND_OVER)
        .expect("hand over");
    wait(client, run.id, |r| r.status == Status::Completed);
    let request = requests.recv_timeout(WAIT).expect("coordinator");
    let task = client
        .tasks(space)
        .list()
        .expect("tasks")
        .into_iter()
        .next()
        .expect("one task");
    (task.coordinator.expect("coordinator run"), request)
}

fn input(request: &Request) -> &[Value] {
    let input = request.body.get("input").and_then(Value::as_array);
    input.expect("input items")
}

/// The rules at the start of a request.
fn rules(request: &Request) -> &str {
    let first = input(request).first().expect("rules");
    assert_eq!(first.get("role"), Some(&json!("developer")));
    first.get("content").and_then(Value::as_str).expect("text")
}

fn attempt(run: &Run) -> Uuid {
    run.chat.as_ref().expect("chat attempt").attempt_id
}

fn assert_closed(request: &Request) {
    let start = Instant::now();
    while !request.output.is_closed() {
        assert!(start.elapsed() < WAIT, "superseded stream still open");
        thread::sleep(Duration::from_millis(10));
    }
}

mod cache;
mod controls;
#[cfg(target_os = "linux")]
mod coordinator;
#[cfg(target_os = "linux")]
mod plugins;
mod streaming;
#[cfg(target_os = "linux")]
mod transcript;
#[cfg(target_os = "linux")]
mod workers;
