use axum::{Json, Router, body::Body, http::HeaderMap, routing::post};
use dux_client::Client;
use dux_protocol::{Prompt, Run, RunId, Status};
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
const DONE: &str = "data: {\"type\":\"response.output_text.delta\",\"delta\":\" world\"}\n\ndata: {\"type\":\"response.completed\"}\n\n";

struct Request {
    body: Value,
    output: channel::Sender<&'static str>,
}

async fn fixture(test: impl FnOnce(&Path, mpsc::Receiver<Request>) + Send + 'static) {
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
                let (output, rx) = channel::channel::<&'static str>(8);
                send.try_send(Request { body, output })
                    .expect("request captured");
                Body::from_stream(stream::unfold(rx, |mut rx| async move {
                    rx.recv().await.map(|s| (Ok::<_, Infallible>(s), rx))
                }))
            },
        ),
    );
    let service = tokio::spawn(async move {
        axum::serve(listener, mock).await.expect("fixture server");
    });
    let home = tempfile::tempdir().expect("private profile");
    let profile = json!({"host":Uuid::new_v4(),"registration":{"client":"test","subject":"local",
        "session":{"access":"example","refresh":"private","plan_enabled":true,"expires":SystemTime::now()+Duration::from_secs(3600)}}});
    fs::write(home.path().join("chatgpt.json"), profile.to_string()).expect("fixture account");
    let path = home.path().to_owned();
    let server = tokio::spawn(async move {
        crate::run_server(&path, url)
            .await
            .expect("local dux server");
    });
    tokio::task::spawn_blocking(move || {
        let start = Instant::now();
        while !home.path().join("server.json").exists() {
            assert!(start.elapsed() < WAIT, "dux did not publish its address");
            thread::sleep(Duration::from_millis(10));
        }
        test(home.path(), requests);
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

#[tokio::test]
async fn a_disconnected_client_can_recover_a_stream_and_reuse_its_request_id() {
    fixture(|home, requests| {
        let first = Client::discover(home).expect("first client");
        let space = first.open_space(home,"default").expect("space").id;
        let mut input = Prompt::new("test","Hello");
        let run = first.chat(space).send(&input).expect("accepted before the first token");
        drop(first);
        let request = requests.recv_timeout(WAIT).expect("provider request");
        assert_eq!(request.body,json!({"model":"test","input":[{"role":"user","content":"Hello"}],"store":false,"stream":true}));
        request.output.blocking_send(HELLO).expect("partial reply");
        let second = Client::discover(home).expect("second client");
        let partial = wait(&second, run.id, |run| run.chat.as_ref().is_some_and(|c| c.answer()=="Hello"));
        assert_eq!(partial.status,Status::Generating);
        assert_eq!(second.chat(space).send(&input).expect("same request"),partial);
        input.text.push('!');
        assert!(second.chat(space).send(&input).is_err());
        request.output.blocking_send(DONE).expect("finish reply");
        let complete = wait(&second,run.id, |run| run.status == Status::Completed);
        let chat = complete.chat.as_ref().expect("saved response");
        assert_eq!(chat.answer(),"Hello world");
        assert_eq!(chat.messages.last().expect("answer").reply_to,chat.messages.first().map(|m|m.id));
        let page = second.space(space,None).expect("space snapshot");
        assert_eq!(page.entries.last().expect("current task").run,complete);
        assert!(!serde_json::to_string(&page).expect("serialized snapshot").contains("private"));
        assert!(requests.try_recv().is_err());
    }).await;
}

#[tokio::test]
async fn a_truncated_stream_keeps_the_partial_answer_and_does_not_retry() {
    fixture(|home, requests| {
        let client = Client::discover(home).expect("client");
        let space = client.open_space(home, "qa").expect("space").id;
        let run = client
            .chat(space)
            .send(&Prompt::new("test", "Check"))
            .expect("send");
        let request = requests.recv_timeout(WAIT).expect("model called");
        request.output.blocking_send(HELLO).expect("send partial");
        drop(request);
        let failed = wait(&client, run.id, |run| run.status == Status::Failed);
        assert_eq!(failed.chat.expect("chat").answer(), "Hello");
        assert!(requests.try_recv().is_err());
    })
    .await;
}
