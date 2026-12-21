use super::*;
use dux_protocol::{Approvals, TaskState};

const DELEGATE: &str = r#"data: {"type":"response.output_text.delta","delta":"I will split this up."}

data: {"type":"response.completed","response":{"status":"completed","output":[{"type":"custom_tool_call","name":"code","namespace":"dux","status":"completed","call_id":"split","input":"await agent.spawn({task:'Find the cause\\nRead every line.'}); await agent.spawn({task:'Check Safari'}); return tasks.wait()"}]}}

"#;
const EFFECTS: &str = r#"data: {"type":"response.completed","response":{"status":"completed","output":[{"type":"custom_tool_call","name":"code","namespace":"dux","status":"completed","call_id":"effect","input":"await fs.write('out/result.txt', 'todo'); await fs.edit('out/result.txt', [{oldText:'todo',newText:'done'}]); await shell.exec('cp out/result.txt result.txt'); return (await fs.read('note.txt')).text"}]}}

"#;
const WRITE: &str = r#"data: {"type":"response.completed","response":{"status":"completed","output":[{"type":"custom_tool_call","name":"code","namespace":"dux","status":"completed","call_id":"effect","input":"await shell.exec('printf done > result.txt'); return (await fs.read('note.txt')).text"}]}}

"#;

fn main_space(client: &Client) -> i64 {
    client.profile().expect("profile").main_space_id
}

fn settled(client: &Client, space: i64, state: TaskState) -> dux_protocol::Task {
    let start = Instant::now();
    loop {
        let task = client
            .tasks(space)
            .list()
            .expect("tasks")
            .pop()
            .expect("one task");
        if task.state == state {
            return task;
        }
        assert!(start.elapsed() < WAIT, "unexpected task: {task:?}");
        thread::sleep(Duration::from_millis(10));
    }
}

fn helper(requests: &mpsc::Receiver<Request>, first: &str) -> (Request, Request) {
    let one = requests.recv_timeout(WAIT).expect("first helper");
    let two = requests.recv_timeout(WAIT).expect("second helper");
    if one.body.to_string().contains(first) {
        (one, two)
    } else {
        (two, one)
    }
}

#[tokio::test]
async fn helpers_work_in_the_folder_where_the_request_began_and_each_effect_is_checked() {
    fixture(|home, requests| {
        let client = Client::discover(home).expect("connect");
        assert_eq!(
            client.profile().expect("profile").approvals,
            Approvals::Auto
        );
        let main = main_space(&client);
        let folder = tempfile::tempdir().expect("folder");
        let later = tempfile::tempdir().expect("another folder");
        fs::write(folder.path().join("note.txt"), "Cookie is dropped").expect("seed");
        fs::write(folder.path().join("AGENTS.md"), "Keep sessions alive").expect("seed");
        fs::write(later.path().join("note.txt"), "Wrong place").expect("seed");
        client
            .set_folder(main, Some(folder.path()))
            .expect("choose a folder");
        assert!(
            client
                .set_folder(main, Some(&folder.path().join("gone")))
                .is_err()
        );
        let receipt = client
            .turn(
                main,
                &Turn::new("Fix the Safari login.\nKeep users signed in."),
            )
            .expect("request");
        let first = requests.recv_timeout(WAIT).expect("coordinator");
        assert!(first.body.to_string().contains("Keep sessions alive"));
        assert!(first.body.to_string().contains("fs.edit(path"));
        first.output.blocking_send(DELEGATE).expect("delegate");
        let (cause, safari) = helper(&requests, "Read every line.");
        client
            .set_folder(main, Some(later.path()))
            .expect("move new work");
        cause.output.blocking_send(EFFECTS).expect("run an effect");
        let check = requests.recv_timeout(WAIT).expect("safety check");
        assert!(!folder.path().join("result.txt").exists());
        let brief = super::checks::brief(&check);
        assert_eq!(
            brief.pointer("/action/input/0"),
            Some(&json!("cp out/result.txt result.txt"))
        );
        assert_eq!(
            brief.pointer("/user_messages"),
            Some(&json!(["Fix the Safari login.\nKeep users signed in."]))
        );
        assert!(
            brief
                .get("untrusted")
                .is_some_and(|t| t.to_string().contains("Read every line."))
        );
        check
            .output
            .blocking_send(super::checks::CLEAR)
            .expect("clear");
        let result = requests.recv_timeout(WAIT).expect("effect finished");
        assert!(
            result.body.to_string().contains("Cookie is dropped"),
            "{}",
            result.body
        );
        assert_eq!(
            fs::read_to_string(folder.path().join("result.txt")).expect("effect"),
            "done"
        );
        assert!(!later.path().join("result.txt").exists());

        let task = settled(&client, main, TaskState::Waiting);
        let goals = task
            .helpers
            .iter()
            .map(|h| (h.goal.as_str(), h.status))
            .collect::<Vec<_>>();
        assert_eq!(
            goals,
            [
                ("Find the cause", Status::Generating),
                ("Check Safari", Status::Generating)
            ]
        );
        let busy = task.helpers.first().expect("helper");
        assert_eq!(busy.operation.as_deref(), Some("fs.read · note.txt"));
        assert!(task.started_at.is_some() && busy.started_at.is_some());
        let detail = client.entry(main, busy.run_id).expect("helper detail");
        assert!(
            detail
                .activity
                .iter()
                .any(|a| a.text == "shell.exec · cp out/result.txt result.txt")
        );

        result.output.blocking_send(DONE).expect("first result");
        safari.output.blocking_send(DONE).expect("second result");
        let wake = requests.recv_timeout(WAIT).expect("coordinator resumes");
        let body = wake.body.to_string();
        assert!(
            body.contains("Keep users signed in.") && body.contains("agent.settled"),
            "{body}"
        );
        assert!(body.contains(&*folder.path().to_string_lossy()), "{body}");
        wake.output.blocking_send(DONE).expect("answer");
        let done = settled(&client, main, TaskState::Completed);
        assert!(done.helpers.iter().all(|h| h.status == Status::Completed));
        let page = client.space(main, None).expect("conversation");
        let texts = page
            .messages
            .iter()
            .map(|p| p.message.text.as_str())
            .collect::<Vec<_>>();
        assert_eq!(
            texts,
            [
                "Fix the Safari login.\nKeep users signed in.",
                "I will split this up.",
                " world"
            ]
        );
        assert_eq!(
            page.messages.last().expect("answer").message.reply_to,
            Some(receipt.message_id)
        );
        assert_eq!(
            page.folder.as_deref(),
            later.path().canonicalize().expect("path").to_str()
        );
        assert!(requests.try_recv().is_err());
    })
    .await;
}

#[tokio::test]
async fn a_plain_answer_keeps_waiting_for_helpers_and_stopping_reaches_them() {
    const SPAWN: &str = r#"data: {"type":"response.completed","response":{"status":"completed","output":[{"type":"custom_tool_call","name":"code","namespace":"dux","status":"completed","call_id":"split","input":"return (await agent.spawn({task:'Check Safari'})).id"}]}}

"#;
    fixture(|home, requests| {
        let client = Client::discover(home).expect("connect");
        let main = main_space(&client);
        client.turn(main, &Turn::new("Check login")).expect("send");
        requests
            .recv_timeout(WAIT)
            .expect("coordinator")
            .output
            .blocking_send(SPAWN)
            .expect("delegate");
        let (coordinator, worker) = helper(&requests, "custom_tool_call_output");
        coordinator.output.blocking_send(DONE).expect("interim");
        let task = settled(&client, main, TaskState::Waiting);
        assert_eq!(client.space(main, None).expect("page").messages.len(), 2);
        client
            .tasks(main)
            .cancel(
                task.id,
                &dux_protocol::TaskControl {
                    request_id: Uuid::new_v4(),
                    expected_revision: task.revision,
                    text: None,
                },
            )
            .expect("stop everything");
        assert_closed(&worker);
        let stopped = settled(&client, main, TaskState::Cancelled);
        assert_eq!(
            stopped.helpers.first().expect("helper").status,
            Status::Cancelled
        );

        let turn = client.turn(main, &Turn::new("Again")).expect("send");
        requests
            .recv_timeout(WAIT)
            .expect("coordinator")
            .output
            .blocking_send(SPAWN)
            .expect("delegate");
        let (open, worker) = helper(&requests, "custom_tool_call_output");
        client
            .chat(main)
            .cancel(turn.run_id, &Control::new(turn.attempt_id))
            .expect("stop the answer");
        assert_closed(&open);
        assert_closed(&worker);
        assert!(requests.try_recv().is_err());
    })
    .await;
}

#[tokio::test]
async fn ask_mode_stops_an_effect_in_a_conversation_until_it_is_allowed() {
    fixture(|home, requests| {
        let client = asking(home);
        let main = main_space(&client);
        let folder = tempfile::tempdir().expect("folder");
        fs::write(folder.path().join("note.txt"), "Ready").expect("seed");
        client
            .set_folder(main, Some(folder.path()))
            .expect("choose a folder");
        let turn = client.turn(main, &Turn::new("Write it")).expect("send");
        requests
            .recv_timeout(WAIT)
            .expect("model")
            .output
            .blocking_send(WRITE)
            .expect("effect");
        let pending = wait(&client, turn.run_id, |r| {
            matches!(r.status, Status::AwaitingApproval { .. })
        });
        assert!(pending.draft.contains("result.txt"));
        assert!(!folder.path().join("result.txt").exists());
        client.decide(turn.run_id, true).expect("allow");
        requests
            .recv_timeout(WAIT)
            .expect("continue")
            .output
            .blocking_send(DONE)
            .expect("answer");
        wait(&client, turn.run_id, |r| r.status == Status::Completed);
        assert!(folder.path().join("result.txt").exists());
    })
    .await;
}

#[tokio::test]
async fn a_correction_reaches_running_work_and_a_silent_stop_is_reported() {
    const SPAWN: &str = r#"data: {"type":"response.completed","response":{"status":"completed","output":[{"type":"custom_tool_call","name":"code","namespace":"dux","status":"completed","call_id":"split","input":"await agent.spawn({task:'Check Safari'}); return tasks.wait()"}]}}

"#;
    const TELL: &str = r#"data: {"type":"response.completed","response":{"status":"completed","output":[{"type":"custom_tool_call","name":"code","namespace":"dux","status":"completed","call_id":"tell","input":"const [task]=await tasks.list(); await tasks.tell(task.id,'Include Firefox'); return 'passed on'"}]}}

"#;
    fixture(|home, requests| {
        let client = Client::discover(home).expect("connect");
        let main = main_space(&client);
        let first = client.turn(main, &Turn::new("Check login")).expect("send");
        let start = requests.recv_timeout(WAIT).expect("coordinator");
        start.output.blocking_send(SPAWN).expect("delegate");
        let _worker = requests.recv_timeout(WAIT).expect("helper");
        settled(&client, main, TaskState::Waiting);

        let second = client
            .turn(main, &Turn::new("Firefox too please"))
            .expect("correct it");
        let correction = requests.recv_timeout(WAIT).expect("second answer");
        correction.output.blocking_send(TELL).expect("pass it on");
        let (answer, woken) = helper(&requests, "passed on");
        answer.output.blocking_send(DONE).expect("answer");
        wait(&client, second.run_id, |r| r.status == Status::Completed);
        let body = woken.body.to_string();
        assert!(
            body.contains("Include Firefox") && body.contains("Firefox too please"),
            "{body}"
        );

        // The coordinator's own run is private, so its failure needs a message of its own.
        drop(woken);
        settled(&client, main, TaskState::Blocked);
        let report = requests.recv_timeout(WAIT).expect("report");
        assert!(
            report
                .body
                .to_string()
                .contains("stopped before it was finished")
        );
        report.output.blocking_send(DONE).expect("word the report");
        let start = Instant::now();
        loop {
            let page = client.space(main, None).expect("conversation");
            let last = &page.messages.last().expect("message").message;
            if last.reply_to == Some(first.message_id) {
                assert_eq!(last.text, " world");
                break;
            }
            assert!(start.elapsed() < WAIT, "missing report: {last:?}");
            thread::sleep(Duration::from_millis(10));
        }
    })
    .await;
}
