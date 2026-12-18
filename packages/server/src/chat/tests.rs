use axum::{Json, Router, body::Body, http::HeaderMap, routing::post};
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

struct Request {
    body: Value,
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
        let space = first.open_space(home, "default").expect("space").id;
        let mut input = Prompt::new("test", "Hello");
        let run = first
            .chat(space)
            .send(&input)
            .expect("accepted before the first token");
        drop(first);
        let request = requests.recv_timeout(WAIT).expect("provider request");
        let expected = json!({
            "model": "test",
            "instructions": include_str!("../../../agent/src/prompt/system.md").trim_end(),
            "input": [{"role":"user","content":"Hello"}],
            "tools": [{"type":"namespace","name":"dux","description":"Run code in the project.",
                 "tools":[{"type":"custom","name":"code","description":dux_agent::CODE}]}],
            "include":["reasoning.encrypted_content"],
            "store":false,
            "stream":true
        });
        assert_eq!(request.body, expected);
        request.output.blocking_send(HELLO).expect("partial reply");
        let second = Client::discover(home).expect("second client");
        let partial = wait(&second, run.id, |run| {
            run.chat.as_ref().is_some_and(|c| c.answer() == "Hello")
        });
        assert_eq!(partial.status, Status::Generating);
        assert_eq!(
            second.chat(space).send(&input).expect("same request"),
            partial
        );
        input.text.push('!');
        assert!(second.chat(space).send(&input).is_err());
        request.output.blocking_send(DONE).expect("finish reply");
        let complete = wait(&second, run.id, |run| run.status == Status::Completed);
        let chat = complete.chat.as_ref().expect("saved response");
        assert_eq!(chat.answer(), "Hello world");
        let usage = chat.usage.expect("reported usage");
        assert_eq!((usage.input_tokens, usage.output_tokens), (42, 2));
        assert_eq!(
            chat.messages.last().expect("answer").reply_to,
            chat.messages.first().map(|m| m.id)
        );
        let page = second.space(space, None).expect("space snapshot");
        assert_eq!(page.entries.last().expect("current task").run, complete);
        assert!(
            !serde_json::to_string(&page)
                .expect("serialized snapshot")
                .contains("private")
        );
        assert!(requests.try_recv().is_err());
    })
    .await;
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

#[tokio::test]
async fn selected_context_and_completed_history_are_scoped_to_the_space() {
    fixture(|home, requests| {
        let client = Client::discover(home).expect("client");
        let project = home.join("project");
        fs::create_dir_all(project.join(".agents/skills/verify")).expect("skill directory");
        fs::write(project.join("AGENTS.md"), "Run unit tests").expect("project instructions");
        fs::write(
            project.join(".agents/skills/verify/SKILL.md"),
            "---\ndescription: Check changes\n---\nTest boundary cases",
        )
        .expect("skill");
        let dev = client.open_space(&project, "dev").expect("dev space").id;
        let qa = client.open_space(&project, "qa").expect("qa space").id;
        let catalog = client.chat(dev).skills().expect("skills");
        assert!(
            catalog
                .iter()
                .any(|s| s.name == "verify" && s.description == "Check changes")
        );
        let mut prompt = Prompt::new("test", "Use the skill");
        prompt.skills.push("verify".to_owned());
        let run = client.chat(dev).send(&prompt).expect("submit");
        let request = requests.recv_timeout(WAIT).expect("selected skill");
        let instructions = request
            .body
            .get("instructions")
            .and_then(Value::as_str)
            .expect("instructions");
        assert!(
            instructions.contains("Run unit tests") && instructions.contains("Test boundary cases")
        );
        request.output.blocking_send(DONE).expect("finish");
        wait(&client, run.id, |run| run.status == Status::Completed);
        let page = client.space(dev, None).expect("snapshot");
        assert!(
            page.entries
                .last()
                .expect("task")
                .activity
                .iter()
                .any(|a| a.text == "Loaded AGENTS.md, verify")
        );
        for (space, expected) in [(dev, 3), (qa, 1)] {
            let other = client
                .chat(space)
                .send(&Prompt::new("test", "Next"))
                .expect("send next");
            let request = requests.recv_timeout(WAIT).expect("next request");
            let body = request.body.to_string();
            assert!(body.contains("Run unit tests"));
            assert!(!body.contains("Test boundary cases") && !body.contains("Loaded AGENTS"));
            assert_eq!(
                request
                    .body
                    .get("input")
                    .and_then(Value::as_array)
                    .expect("history")
                    .len(),
                expected
            );
            request.output.blocking_send(DONE).expect("finish");
            wait(&client, other.id, |run| run.status == Status::Completed);
        }
        prompt.skills = vec!["../secret".into()];
        prompt.request_id = Uuid::new_v4();
        assert!(client.chat(dev).send(&prompt).is_err());
        assert!(requests.try_recv().is_err());
    })
    .await;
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

#[tokio::test]
async fn steering_and_stale_controls_are_isolated_to_the_selected_task() {
    fixture(|home, requests| {
        let first = Client::discover(home).expect("first client");
        let second = Client::discover(home).expect("second client");
        let space = first.open_space(home, "dev").expect("dev").id;
        let qa = first.open_space(home, "qa").expect("qa").id;
        let dev = first.chat(space);
        let login = dev
            .send(&Prompt::new("test", "Check login"))
            .expect("login");
        let old = requests.recv_timeout(WAIT).expect("first model call");
        old.output.blocking_send(HELLO).expect("login partial");
        wait(&second, login.id, |run| {
            run.chat.as_ref().is_some_and(|c| c.answer() == "Hello")
        });
        let build = dev
            .send(&Prompt::new("test", "Build duration?"))
            .expect("independent question");
        let other = requests.recv_timeout(WAIT).expect("build model call");
        assert!(!other.body.to_string().contains("Check login"));
        let instruction = Steer::new("Include Safari");
        assert!(second.chat(qa).steer(login.id, &instruction).is_err());
        let next = second
            .chat(space)
            .steer(login.id, &instruction)
            .expect("steered");
        assert_eq!(next.id, login.id);
        assert_ne!(attempt(&login), attempt(&next));
        let updated = requests.recv_timeout(WAIT).expect("replacement");
        assert_closed(&old);
        assert_eq!(
            updated.body.get("input"),
            Some(&json!([
                {"role":"user","content":"Check login"},
                {"role":"user","content":"Include Safari"}
            ]))
        );
        assert_eq!(
            dev.steer(login.id, &instruction).expect("steer retry"),
            next
        );
        assert!(
            dev.cancel(login.id, &Control::new(attempt(&login)))
                .is_err()
        );
        let cancel = Control::new(attempt(&next));
        let cancelled = dev.cancel(login.id, &cancel).expect("cancel active stream");
        assert_eq!(cancelled.status, Status::Cancelled);
        assert_closed(&updated);
        assert_eq!(
            dev.cancel(login.id, &cancel).expect("cancel retry"),
            cancelled
        );
        assert_eq!(
            second.show(build.id).expect("independent task").status,
            Status::Generating
        );
        other
            .output
            .blocking_send(DONE)
            .expect("finish independent question");
        wait(&first, build.id, |run| run.status == Status::Completed);
        let resume = Control::new(attempt(&cancelled));
        let resumed = dev.resume(login.id, &resume).expect("explicit resume");
        assert_eq!(
            dev.resume(login.id, &resume).expect("retry resume"),
            resumed
        );
        assert_eq!(
            dev.cancel(login.id, &cancel).expect("old cancel retry"),
            resumed
        );
        assert!(
            dev.cancel(login.id, &Control::new(attempt(&cancelled)))
                .is_err()
        );
        let final_call = requests.recv_timeout(WAIT).expect("resumed call");
        assert_eq!(final_call.body.get("input"), updated.body.get("input"));
        final_call.output.blocking_send(DONE).expect("finish");
        let finished = wait(&first, login.id, |r| r.status == Status::Completed);
        let chat = finished.chat.expect("answer");
        assert_eq!(chat.answer(), " world");
        assert_eq!(chat.messages.len(), 3);
        assert_eq!(
            chat.messages.last().expect("answer").reply_to,
            chat.messages.get(1).map(|m| m.id)
        );
        assert!(dev.steer(login.id, &Steer::new("Too late")).is_err());
        assert!(requests.try_recv().is_err());
    })
    .await;
}

#[tokio::test]
async fn restart_keeps_partial_text_and_requires_an_explicit_resume() {
    restarting_fixture(|home, requests, restart| {
        let first = Client::discover(home).expect("first server");
        let space = first.open_space(home, "dev").expect("space").id;
        let prompt = Prompt::new("test", "Long task");
        let task = first.chat(space).send(&prompt).expect("start");
        let call = requests.recv_timeout(WAIT).expect("stream");
        call.output.blocking_send(HELLO).expect("partial");
        wait(&first, task.id, |r| {
            r.chat.as_ref().is_some_and(|c| c.answer() == "Hello")
        });
        first.stop(home).expect("stop mid-stream");
        restart.blocking_send(()).expect("start second server");
        let start = Instant::now();
        while !home.join("server.json").exists() {
            assert!(start.elapsed() < WAIT, "restart timed out");
            thread::sleep(Duration::from_millis(10));
        }
        let second = Client::discover(home).expect("new server");
        let interrupted = second.chat(space).send(&prompt).expect("repeat request");
        assert_eq!(interrupted.status, Status::Interrupted);
        assert_eq!(interrupted.chat.as_ref().expect("chat").answer(), "Hello");
        assert!(requests.try_recv().is_err());
        let control = Control::new(attempt(&interrupted));
        let replacement = second
            .chat(space)
            .resume(task.id, &control)
            .expect("resume");
        assert_ne!(attempt(&replacement), attempt(&task));
        let new_call = requests.recv_timeout(WAIT).expect("new stream");
        new_call.output.blocking_send(DONE).expect("finish");
        wait(&second, task.id, |r| r.status == Status::Completed);
        assert!(requests.try_recv().is_err());
    })
    .await;
}

#[tokio::test]
async fn chat_requires_plan_access_before_calling_the_provider() {
    fixture(|home, requests| {
        let path = home.join("chatgpt.json");
        let saved = fs::read_to_string(&path).expect("fixture account");
        let restricted = saved.replace("\"plan_enabled\":true", "\"plan_enabled\":false");
        assert_ne!(saved, restricted);
        fs::write(path, restricted).expect("remove plan access");
        let client = Client::discover(home).expect("client");
        let space = client.open_space(home, "default").expect("space").id;
        let task = client
            .chat(space)
            .send(&Prompt::new("test", "Private message"))
            .expect("save request");
        let failed = wait(&client, task.id, |run| run.status == Status::Failed);
        let reason = failed.chat.expect("chat").error.expect("error");
        assert!(reason.contains("allow dux to use your ChatGPT plan"));
        assert!(requests.try_recv().is_err());
    })
    .await;
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn only_completed_code_calls_run_and_the_next_turn_sees_only_the_returned_data() {
    const TOOL: &str = r#"data: {"type":"response.custom_tool_call_input.delta","delta":"await shell.exec('untrusted')"}

data: {"type":"response.completed","response":{"status":"completed","usage":{"input_tokens":11,"output_tokens":5},"output":[{"type":"reasoning","encrypted_content":"opaque","summary":[]},{"type":"custom_tool_call","name":"code","namespace":"dux","status":"completed","call_id":"c1","input":"return (await fs.read('report.txt')).text.length"}]}}

"#;
    fixture(|home, requests| {
        let project = tempfile::tempdir().expect("project");
        fs::write(project.path().join("report.txt"), "private data").expect("seed report");
        let client = Client::discover(home).expect("client");
        let space = client.open_space(project.path(), "dev").expect("space").id;
        let run = client
            .chat(space)
            .send(&Prompt::new("test", "Count bytes"))
            .expect("send");
        let first = requests.recv_timeout(WAIT).expect("first model turn");
        first.output.blocking_send(TOOL).expect("tool-only reply");
        let second = requests.recv_timeout(WAIT).expect("model continuation");
        let items = second
            .body
            .get("input")
            .and_then(Value::as_array)
            .expect("input array");
        assert!(
            items
                .iter()
                .any(|v| v.get("encrypted_content") == Some(&json!("opaque")))
        );
        let result = items.last().expect("tool output");
        assert_eq!(result.get("type"), Some(&json!("custom_tool_call_output")));
        assert_eq!(result.get("call_id"), Some(&json!("c1")));
        let output: Value = serde_json::from_str(
            result
                .get("output")
                .and_then(Value::as_str)
                .expect("output string"),
        )
        .expect("valid JSON");
        assert_eq!(output.get("value"), Some(&json!(12)), "{output}");
        assert!(!second.body.to_string().contains("private data"));
        second.output.blocking_send(DONE).expect("reply");
        let done = wait(&client, run.id, |r| r.status == Status::Completed);
        let chat = done.chat.expect("visible reply");
        assert_eq!(chat.answer(), " world");
        let usage = chat.usage.expect("aggregate usage");
        assert_eq!((usage.input_tokens, usage.output_tokens), (53, 7));
        let calls = client.code(space).calls(run.id).expect("inspect");
        assert_eq!(calls.len(), 1);
        assert_eq!(
            output.get("call"),
            calls.first().map(|c| json!(c.id)).as_ref()
        );
        assert_eq!(
            client
                .code(space)
                .save(&dux_protocol::Save {
                    name: "size".into(),
                    from: calls.first().expect("completed").id
                })
                .expect("save"),
            "size@1"
        );
    })
    .await;
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_background_agent_can_be_steered_directly_while_its_parent_waits() {
    fixture(|home,requests|{
        use dux_protocol::{Decision,Execute,Program};
        let project=tempfile::tempdir().expect("project");
        let client=Client::discover(home).expect("client");
        let space=client.open_space(project.path(),"dev").expect("space").id;
        let code=client.code(space);
        let source="const worker = await agent.spawn({model:'test',task:'Check login'}); return await worker.result()";
        let request=Execute::new(Program::Eval{source:source.into()},json!({}));
        let run=code.execute(&request).expect("parent");
        let pending=wait(&client,run.id,|r|r.status!=Status::Generating);
        let approval=match pending.status{Status::AwaitingApproval{approval}=>Some(approval),_=>None}.expect("agent approval");
        assert!(requests.try_recv().is_err());
        client.answer(run.id,Decision{approval,allow:true}).expect("approve");
        let _first=requests.recv_timeout(WAIT).expect("first worker");
        let child=*code.runs().expect("child").first().expect("worker ID");
        assert_ne!(child,run.id);
        assert_eq!(client.space(space,None).expect("timeline").entries.len(),1);
        assert_eq!(client.space(space,Some(child)).expect("focus worker").entries.last().map(|e|e.run.id),Some(child));
        client.steer(space,child,Steer::new("Also Safari")).expect("steer");
        let next=requests.recv_timeout(WAIT).expect("replacement");
        assert!(next.body.to_string().contains("Also Safari"));
        next.output.blocking_send(DONE).expect("finish worker");
        let parent=wait(&client,run.id,|r|r.status==Status::Completed);
        assert_eq!(parent.chat.expect("result").answer(),r#"" world""#);
        let timeline=client.space(space,None).expect("parent activity");
        assert!(timeline.entries.last().expect("parent").activity.iter().any(|e|e.text=="Also Safari"));
        assert!(requests.try_recv().is_err());
    }).await;
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn steering_during_code_approval_retires_the_worker_and_its_decision() {
    const EFFECT: &str = r#"data: {"type":"response.completed","response":{"output":[{"type":"custom_tool_call","name":"code","namespace":"dux","status":"completed","call_id":"c2","input":"return await shell.exec('touch unwanted')"}]}}

"#;
    fixture(|home, requests| {
        let project = tempfile::tempdir().expect("project");
        let client = Client::discover(home).expect("client");
        let space = client.open_space(project.path(), "work").expect("space").id;
        let run = client
            .chat(space)
            .send(&Prompt::new("test", "Check status"))
            .expect("prompt");
        requests
            .recv_timeout(WAIT)
            .expect("request")
            .output
            .blocking_send(EFFECT)
            .expect("code");
        let pending = wait(&client, run.id, |r| r.status != Status::Generating);
        let token = match pending.status {
            Status::AwaitingApproval { approval } => Some(approval),
            _ => None,
        }
        .expect("a pending operation");
        let next = client
            .steer(space, run.id, Steer::new("Only read the report"))
            .expect("replace");
        assert!(next.draft.is_empty());
        assert!(
            client
                .answer(
                    run.id,
                    dux_protocol::Decision {
                        approval: token,
                        allow: true
                    }
                )
                .is_err()
        );
        let next = requests.recv_timeout(WAIT).expect("new request");
        next.output.blocking_send(DONE).expect("replacement");
        wait(&client, run.id, |r| r.status == Status::Completed);
        let calls = client.code(space).calls(run.id).expect("calls");
        let call = calls.first().expect("interrupted call");
        assert_eq!(call.state, "interrupted");
        assert_eq!(
            call.operations.first().expect("operation").state,
            "cancelled"
        );
        assert!(!project.path().join("unwanted").exists());
    })
    .await;
}
