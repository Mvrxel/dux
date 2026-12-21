use super::*;

const HAND_OVER: &str = r#"data: {"type":"response.completed","response":{"output":[{"type":"custom_tool_call","name":"code","namespace":"dux","status":"completed","call_id":"create","input":"await tasks.create({goal:'Fix login'}); return 'started'"}]}}

"#;
const SPAWN: &str = r#"data: {"type":"response.completed","response":{"output":[{"type":"custom_tool_call","name":"code","namespace":"dux","status":"completed","call_id":"spawn","input":"const w=await agent.spawn({task:'Check login'}); return tasks.wait()"}]}}

"#;
const FINISH: &str = r#"data: {"type":"response.completed","response":{"output":[{"type":"custom_tool_call","name":"code","namespace":"dux","status":"completed","call_id":"finish","input":"return tasks.complete({summary:'private diagnosis',reply:['Fixed login.','Safari passed.']})"}]}}

"#;
const ASK: &str = r#"data: {"type":"response.completed","response":{"output":[{"type":"custom_tool_call","name":"code","namespace":"dux","status":"completed","call_id":"ask","input":"return tasks.block({question:'Which browser matters?'})"}]}}

"#;
const ANSWER: &str = r#"data: {"type":"response.completed","response":{"output":[{"type":"custom_tool_call","name":"code","namespace":"dux","status":"completed","call_id":"tell","input":"const t=(await tasks.list())[0]; await tasks.tell(t.id,'The user added something.'); return 'passed on'"}]}}

"#;
const REPORT: &str = r#"data: {"type":"response.completed","response":{"output":[{"type":"custom_tool_call","name":"code","namespace":"dux","status":"completed","call_id":"report","input":"await tasks.report('Found the cause.'); return 'reported'"}]}}

"#;
const EFFECTS: &str = r#"data: {"type":"response.completed","response":{"output":[{"type":"custom_tool_call","name":"code","namespace":"dux","status":"completed","call_id":"effects","input":"return [typeof fs.read, typeof fs.patch, typeof shell, typeof agent, typeof hooks, typeof tasks.wait]"}]}}

"#;

fn say(text: &str) -> &'static str {
    let delta = json!({"type":"response.output_text.delta","delta":text});
    let done = json!({"type":"response.completed","response":{"status":"completed"}});
    Box::leak(format!("data: {delta}\n\ndata: {done}\n\n").into_boxed_str())
}

fn next(requests: &mpsc::Receiver<Request>, purpose: &str) -> Request {
    requests.recv_timeout(WAIT).expect(purpose)
}

fn prompted(request: &Request, role: &str) -> bool {
    request
        .body
        .get("instructions")
        .and_then(Value::as_str)
        .is_some_and(|text| text.contains(role))
}

fn reply(request: &Request, text: &'static str) {
    request.output.blocking_send(text).expect("model output");
}

/// Sends a message and lets its responder hand the work to a coordinator.
fn hand_over(
    client: &Client,
    requests: &mpsc::Receiver<Request>,
    space: i64,
) -> (Run, Request, Request) {
    let run = client
        .chat(space)
        .send(&Prompt::new("test", "Check sign-in"))
        .expect("start");
    let responder = next(requests, "responder");
    assert!(responder.body.to_string().contains("tasks.tell"));
    reply(&responder, HAND_OVER);
    let (a, b) = (next(requests, "first"), next(requests, "second"));
    let (coordinator, responder) = if prompted(&a, dux_agent::COORDINATOR) {
        (a, b)
    } else {
        (b, a)
    };
    reply(&responder, say("I started on the login."));
    let run = wait(client, run.id, |r| r.status == Status::Completed);
    (run, responder, coordinator)
}

fn texts(client: &Client, space: i64) -> Vec<String> {
    client
        .space(space, None)
        .expect("public chat")
        .messages
        .into_iter()
        .map(|p| p.message.text)
        .collect()
}

fn until(ready: impl Fn() -> bool) {
    let start = Instant::now();
    while !ready() {
        assert!(start.elapsed() < WAIT, "the expected state never arrived");
        thread::sleep(Duration::from_millis(10));
    }
}

#[tokio::test]
async fn a_separate_coordinator_does_the_work_and_only_the_responder_writes_to_the_user() {
    fixture(|home, requests| {
        let client = asking(home);
        let space = client.open_space(home, "login").expect("space").id;
        let (run, responder, coordinator) = hand_over(&client, &requests, space);
        assert!(coordinator.body.to_string().contains("Check sign-in"));
        let task = client
            .tasks(space)
            .list()
            .expect("tasks")
            .pop()
            .expect("task");
        let owner = task.coordinator.expect("coordinator");
        assert_ne!(owner, run.id);

        reply(&coordinator, SPAWN);
        wait(&client, owner, |r| {
            matches!(r.status, Status::AwaitingApproval { .. })
        });
        client.decide(owner, true).expect("approve worker");
        let worker = next(&requests, "worker");
        assert!(prompted(&worker, dux_agent::WORKER), "{}", worker.body);
        reply(&worker, DONE);
        let wake = next(&requests, "coordinator resumes");
        assert!(prompted(&wake, dux_agent::COORDINATOR), "{}", wake.body);
        assert!(wake.body.to_string().contains("agent.settled"));
        reply(&wake, FINISH);

        let words = next(&requests, "responder words the result");
        let body = words.body.to_string();
        assert!(
            body.contains("Fixed login.") && body.contains("Safari passed."),
            "{body}"
        );
        assert!(!body.contains("private diagnosis"), "{body}");
        assert!(
            words
                .body
                .to_string()
                .contains(crate::engine::reports::HEADING)
        );
        let role = |r: &Request| r.body.get("instructions").cloned();
        assert_eq!(
            role(&words),
            role(&responder),
            "one agent talks to the user"
        );
        assert_eq!(
            texts(&client, space).len(),
            2,
            "nothing is public before the responder speaks"
        );
        reply(&words, say("Login is fixed, Safari included."));
        until(|| texts(&client, space).len() == 3);
        let page = client.space(space, None).expect("page");
        let last = page.messages.last().expect("answer");
        assert_eq!(last.message.text, "Login is fixed, Safari included.");
        assert_eq!(last.message.reply_to, Some(task.origin));
        assert_eq!(last.task_ids, vec![task.id]);
        let interface = Client::discover(home).expect("another client");
        let live = interface.workspace(space).expect("live page");
        let shown = live.page().messages.last().expect("a report is shown");
        assert_eq!(shown.message.id, last.message.id);
        let done = client.tasks(space).get(task.id).expect("task");
        assert_eq!(done.state, dux_protocol::TaskState::Completed);

        let mut follow = Prompt::new("test", "Which browser?");
        follow.reply_to = Some(last.message.id);
        client.chat(space).send(&follow).expect("reply");
        let quoted = next(&requests, "follow-up");
        assert!(
            quoted
                .body
                .to_string()
                .contains("Login is fixed, Safari included.")
        );
        reply(&quoted, DONE);
        assert!(requests.try_recv().is_err());
    })
    .await;
}

#[tokio::test]
async fn the_users_words_reach_a_working_coordinator_before_it_can_finish() {
    fixture(|home, requests| {
        let client = Client::discover(home).expect("connect");
        let space = client.open_space(home, "login").expect("space").id;
        let (_, _, coordinator) = hand_over(&client, &requests, space);
        let task = client
            .tasks(space)
            .list()
            .expect("tasks")
            .pop()
            .expect("task");
        client
            .chat(space)
            .send(&Prompt::new("test", "Keep the public API"))
            .expect("correction");
        reply(&next(&requests, "responder"), ANSWER);
        reply(
            &next(&requests, "responder continues"),
            say("I passed that on."),
        );
        assert!(
            !coordinator.output.is_closed(),
            "a note must not stop the coordinator"
        );
        until(|| texts(&client, space).len() == 4);

        reply(&coordinator, FINISH);
        let again = next(&requests, "the coordinator reconsiders");
        let body = again.body.to_string();
        assert!(
            body.contains("Keep the public API") && body.contains("private diagnosis"),
            "{body}"
        );
        assert_eq!(
            texts(&client, space).len(),
            4,
            "the early result stays private"
        );
        reply(&again, FINISH);
        reply(
            &next(&requests, "announcement"),
            say("Done, with the API unchanged."),
        );
        until(|| texts(&client, space).len() == 5);
        assert_eq!(
            client.tasks(space).get(task.id).expect("task").state,
            dux_protocol::TaskState::Completed
        );
        assert!(requests.try_recv().is_err());
    })
    .await;
}

#[tokio::test]
async fn a_question_and_its_answer_travel_through_the_responder() {
    fixture(|home, requests| {
        let client = Client::discover(home).expect("connect");
        let space = client.open_space(home, "login").expect("space").id;
        let (_, _, coordinator) = hand_over(&client, &requests, space);
        reply(&coordinator, ASK);
        let words = next(&requests, "question");
        assert!(words.body.to_string().contains("Which browser matters?"));
        reply(&words, say("Which browser matters most to you?"));
        until(|| texts(&client, space).len() == 3);
        client
            .chat(space)
            .send(&Prompt::new("test", "Safari first"))
            .expect("answer");
        reply(&next(&requests, "responder"), ANSWER);
        let (a, b) = (next(&requests, "first"), next(&requests, "second"));
        let (coordinator, responder) = if a.body.to_string().contains("instructions_newest_first") {
            (a, b)
        } else {
            (b, a)
        };
        assert!(coordinator.body.to_string().contains("Safari first"));
        reply(&responder, say("Noted."));
        reply(&coordinator, FINISH);
        reply(&next(&requests, "result"), say("Fixed."));
        until(|| texts(&client, space).last().is_some_and(|t| t == "Fixed."));
    })
    .await;
}

#[tokio::test]
async fn progress_reaches_the_user_while_the_coordinator_keeps_working() {
    fixture(|home, requests| {
        let client = Client::discover(home).expect("connect");
        let space = client.open_space(home, "login").expect("space").id;
        let (_, _, coordinator) = hand_over(&client, &requests, space);
        reply(&coordinator, REPORT);
        let (a, b) = (next(&requests, "first"), next(&requests, "second"));
        let (coordinator, words) = if prompted(&a, dux_agent::COORDINATOR) {
            (a, b)
        } else {
            (b, a)
        };
        assert!(words.body.to_string().contains("Found the cause."));
        reply(&words, say("I found the cause."));
        until(|| texts(&client, space).len() == 3);
        let task = client
            .tasks(space)
            .list()
            .expect("tasks")
            .pop()
            .expect("task");
        assert_eq!(task.state, dux_protocol::TaskState::Active);
        reply(&coordinator, FINISH);
        reply(&next(&requests, "result"), say("Fixed."));
        until(|| texts(&client, space).len() == 4);
    })
    .await;
}

#[tokio::test]
async fn a_report_survives_a_restart_and_a_silent_responder() {
    restarting_fixture(|home, requests, restart| {
        let client = Client::discover(home).expect("connect");
        let space = client.open_space(home, "login").expect("space").id;
        let (_, _, coordinator) = hand_over(&client, &requests, space);
        reply(&coordinator, FINISH);
        let _words = next(&requests, "announcement");
        client.stop(home).expect("stop mid-announcement");
        restart.blocking_send(()).expect("restart");
        until(|| home.join("server.json").exists());
        let client = Client::discover(home).expect("reconnect");
        let expected = [
            "Check sign-in",
            "I started on the login.",
            "Fixed login.",
            "Safari passed.",
        ];
        assert_eq!(texts(&client, space), expected);
        thread::sleep(Duration::from_millis(1200));
        assert_eq!(
            texts(&client, space),
            expected,
            "a report is published once"
        );
        assert!(requests.try_recv().is_err());
    })
    .await;
}

#[tokio::test]
async fn a_project_responder_can_read_but_has_no_effects() {
    fixture(|home, requests| {
        let project = tempfile::tempdir().expect("project");
        let client = Client::discover(home).expect("connect");
        let space = client.open_space(project.path(), "dev").expect("space").id;
        let run = client
            .chat(space)
            .send(&Prompt::new("test", "Change it"))
            .expect("start");
        reply(&next(&requests, "responder"), EFFECTS);
        let call = next(&requests, "continuation");
        let output = call
            .body
            .pointer("/input")
            .and_then(Value::as_array)
            .and_then(|items| items.last())
            .and_then(|item| item.get("output"))
            .and_then(Value::as_str)
            .expect("tool output");
        let output: Value = serde_json::from_str(output).expect("JSON");
        assert_eq!(
            output.get("value"),
            Some(&json!([
                "function",
                "undefined",
                "undefined",
                "undefined",
                "undefined",
                "undefined"
            ]))
        );
        reply(&call, DONE);
        wait(&client, run.id, |r| r.status == Status::Completed);
    })
    .await;
}

#[tokio::test]
async fn private_success_stays_out_of_public_messages_and_replay() {
    const CREATE: &str = r#"data: {"type":"response.completed","response":{"output":[{"type":"custom_tool_call","name":"code","namespace":"dux","status":"completed","call_id":"create","input":"await tasks.create({goal:'Check settings',notify:'never'}); return chat.reply('On it.')"}]}}

"#;
    const SILENT: &str = r#"data: {"type":"response.completed","response":{"output":[{"type":"custom_tool_call","name":"code","namespace":"dux","status":"completed","call_id":"silent","input":"return tasks.complete({summary:'Private evidence',reply:'Optional reply'})"}]}}

"#;
    fixture(|home, requests| {
        let client = Client::discover(home).expect("client");
        let space = client.open_space(home, "qa").expect("space").id;
        let mut live = client.live(space).expect("public stream");
        let before = live.view().clone();
        let run = client
            .chat(space)
            .send(&Prompt::new("test", "Check settings"))
            .expect("start");
        requests
            .recv_timeout(WAIT)
            .expect("model")
            .output
            .blocking_send(CREATE)
            .expect("hand over");
        wait(&client, run.id, |r| r.status == Status::Completed);
        reply(&next(&requests, "coordinator"), SILENT);
        until(|| {
            client
                .tasks(space)
                .list()
                .expect("tasks")
                .first()
                .is_some_and(|t| t.state.terminal())
        });
        let after = client.home(space).expect("public history");
        while live.view().cursor.seq < after.cursor.seq {
            let frame = live.next_frame().expect("public change");
            let body = serde_json::to_string(&frame).expect("public JSON");
            assert!(!body.contains("Private evidence") && !body.contains("Optional reply"));
        }
        assert_eq!(live.view(), &after);
        assert_eq!(client.resume_live(&before).expect("replay").view(), &after);
        assert_eq!(after.history.len(), 2);
        assert!(after.active.is_empty());
        let page = client.space(space, None).expect("page");
        assert_eq!(page.messages.len(), 2);
        assert_eq!(
            page.tasks.first().expect("task").state,
            dux_protocol::TaskState::Completed
        );
        assert!(
            client
                .tasks(space)
                .search("Optional")
                .expect("search")
                .is_empty()
        );
        assert_eq!(
            client
                .tasks(space)
                .search("settings")
                .expect("search")
                .len(),
            1
        );
        let qa = client.open_space(home, "other").expect("other").id;
        let mut input = Prompt::new("test", "Build duration?");
        input.reply_to = page.messages.first().map(|p| p.message.id);
        assert!(client.chat(qa).send(&input).is_err());
        assert!(
            client
                .tasks(qa)
                .search("settings")
                .expect("search")
                .is_empty()
        );
        assert!(requests.try_recv().is_err());
    })
    .await;
}
