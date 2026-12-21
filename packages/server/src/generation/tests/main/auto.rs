use super::*;
use dux_protocol::{Approvals, TaskState};

const HAND_OVER: &str = r#"data: {"type":"response.completed","response":{"status":"completed","output":[{"type":"custom_tool_call","name":"code","namespace":"dux","status":"completed","call_id":"create","input":"await tasks.create({goal:'Fix the login'}); return chat.reply('On it.')"}]}}

"#;
const START: &str = r#"data: {"type":"response.completed","response":{"status":"completed","output":[{"type":"custom_tool_call","name":"code","namespace":"dux","status":"completed","call_id":"create","input":"await tasks.create({goal:'Fix the login'}); return 'started'"}]}}

"#;
const DELEGATE: &str = r#"data: {"type":"response.output_text.delta","delta":"Splitting this up."}

data: {"type":"response.completed","response":{"status":"completed","output":[{"type":"custom_tool_call","name":"code","namespace":"dux","status":"completed","call_id":"split","input":"await agent.spawn({task:'Find the cause\\nRead every line.'}); await agent.spawn({task:'Check Safari'}); return tasks.wait()"}]}}

"#;
const SPAWN: &str = r#"data: {"type":"response.completed","response":{"status":"completed","output":[{"type":"custom_tool_call","name":"code","namespace":"dux","status":"completed","call_id":"split","input":"await agent.spawn({task:'Check Safari'}); return tasks.wait()"}]}}

"#;
pub(super) const FINISH: &str = r#"data: {"type":"response.completed","response":{"status":"completed","output":[{"type":"custom_tool_call","name":"code","namespace":"dux","status":"completed","call_id":"finish","input":"return tasks.complete({summary:'private diagnosis',reply:'Fixed the Safari login.'})"}]}}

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

/// Sends a message that Main hands over, and returns it with its coordinator.
pub(super) fn hand_over(
    client: &Client,
    requests: &mpsc::Receiver<Request>,
    text: &str,
) -> (dux_protocol::Receipt, Request) {
    let receipt = client
        .turn(main_space(client), &Turn::new(text))
        .expect("send");
    let responder = requests.recv_timeout(WAIT).expect("responder");
    let coordinator = hand_over_from(client, requests, &receipt, responder);
    (receipt, coordinator)
}

/// Lets a waiting responder hand its message over, and returns the coordinator.
pub(super) fn hand_over_from(
    client: &Client,
    requests: &mpsc::Receiver<Request>,
    receipt: &dux_protocol::Receipt,
    responder: Request,
) -> Request {
    responder
        .output
        .blocking_send(HAND_OVER)
        .expect("hand over");
    wait(client, receipt.run_id, |r| r.status == Status::Completed);
    requests.recv_timeout(WAIT).expect("coordinator")
}

/// Waits for the last public message.
pub(super) fn spoken(client: &Client, space: i64, count: usize) -> dux_protocol::Message {
    let start = Instant::now();
    loop {
        let mut page = client.space(space, None).expect("conversation");
        if page.messages.len() == count {
            return page.messages.pop().expect("message").message;
        }
        assert!(
            start.elapsed() < WAIT,
            "missing message: {:?}",
            page.messages
        );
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
        let responder = requests.recv_timeout(WAIT).expect("responder");
        let body = responder.body.to_string();
        assert!(body.contains("Keep sessions alive") && !body.contains("fs.edit(path"));
        client
            .set_folder(main, Some(later.path()))
            .expect("move new work");
        responder
            .output
            .blocking_send(HAND_OVER)
            .expect("hand over");
        let first = requests.recv_timeout(WAIT).expect("coordinator");
        let body = first.body.to_string();
        assert!(
            body.contains("Keep sessions alive")
                && body.contains("fs.edit(path")
                && body.contains("Keep users signed in.")
                && body.contains(&*folder.path().to_string_lossy()),
            "{body}"
        );
        first.output.blocking_send(DELEGATE).expect("delegate");
        let (cause, safari) = helper(&requests, "Read every line.");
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
        wake.output.blocking_send(FINISH).expect("finish");
        let report = requests.recv_timeout(WAIT).expect("report");
        let body = report.body.to_string();
        assert!(
            body.contains("Fixed the Safari login.") && !body.contains("private diagnosis"),
            "{body}"
        );
        report.output.blocking_send(DONE).expect("answer");
        let answer = spoken(&client, main, 3);
        assert_eq!(answer.reply_to, Some(receipt.message_id));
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
                "On it.",
                " world"
            ]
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
async fn stopping_a_task_or_the_answer_that_started_it_reaches_everyone_at_work() {
    fixture(|home, requests| {
        let client = Client::discover(home).expect("connect");
        let main = main_space(&client);
        let (_, coordinator) = hand_over(&client, &requests, "Check login");
        coordinator.output.blocking_send(SPAWN).expect("delegate");
        let worker = requests.recv_timeout(WAIT).expect("worker");
        let task = settled(&client, main, TaskState::Waiting);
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
            .expect("responder")
            .output
            .blocking_send(START)
            .expect("hand over");
        let (answer, coordinator) = helper(&requests, "custom_tool_call_output");
        client
            .chat(main)
            .cancel(turn.run_id, &Control::new(turn.attempt_id))
            .expect("stop the answer");
        assert_closed(&answer);
        assert_closed(&coordinator);
        let tasks = client.tasks(main).list().expect("tasks");
        assert!(tasks.iter().all(|t| t.state == TaskState::Cancelled));
        assert!(requests.try_recv().is_err());
    })
    .await;
}

#[tokio::test]
async fn ask_mode_stops_an_effect_of_a_coordinator_until_it_is_allowed() {
    fixture(|home, requests| {
        let client = asking(home);
        let main = main_space(&client);
        let folder = tempfile::tempdir().expect("folder");
        fs::write(folder.path().join("note.txt"), "Ready").expect("seed");
        client
            .set_folder(main, Some(folder.path()))
            .expect("choose a folder");
        let (_, coordinator) = hand_over(&client, &requests, "Write it");
        coordinator.output.blocking_send(WRITE).expect("effect");
        let lead = settled(&client, main, TaskState::Active)
            .coordinator
            .expect("coordinator");
        let pending = wait(&client, lead, |r| {
            matches!(r.status, Status::AwaitingApproval { .. })
        });
        assert!(pending.draft.contains("result.txt"));
        let page = client.space(main, None).expect("conversation");
        assert!(
            page.entries.iter().any(|e| e.run.id == lead),
            "the user must be able to decide in the conversation"
        );
        assert!(!folder.path().join("result.txt").exists());
        client.decide(lead, true).expect("allow");
        let next = requests.recv_timeout(WAIT).expect("continue");
        assert!(folder.path().join("result.txt").exists());
        let task = settled(&client, main, TaskState::Active);
        let lead = task.lead.expect("the coordinator's own work is visible");
        assert_eq!(lead.operation.as_deref(), Some("fs.read · note.txt"));
        next.output.blocking_send(FINISH).expect("finish");
        requests
            .recv_timeout(WAIT)
            .expect("report")
            .output
            .blocking_send(DONE)
            .expect("answer");
        assert_eq!(spoken(&client, main, 3).text, " world");
    })
    .await;
}

#[tokio::test]
async fn a_correction_reaches_running_work_and_its_report_answers_the_correction() {
    const TELL: &str = r#"data: {"type":"response.completed","response":{"status":"completed","output":[{"type":"custom_tool_call","name":"code","namespace":"dux","status":"completed","call_id":"tell","input":"const [task]=await tasks.list(); await tasks.tell(task.id,'Include Firefox'); return 'passed on'"}]}}

"#;
    fixture(|home, requests| {
        let client = Client::discover(home).expect("connect");
        let main = main_space(&client);
        let (first, coordinator) = hand_over(&client, &requests, "Check login");
        coordinator.output.blocking_send(SPAWN).expect("delegate");
        let _worker = requests.recv_timeout(WAIT).expect("helper");
        settled(&client, main, TaskState::Waiting);

        let second = client
            .turn(main, &Turn::new("Firefox too please"))
            .expect("correct it");
        let correction = requests.recv_timeout(WAIT).expect("second answer");
        assert!(
            correction
                .body
                .to_string()
                .contains(&first.message_id.to_string()),
            "the responder knows which message started the work"
        );
        correction.output.blocking_send(TELL).expect("pass it on");
        let (answer, woken) = helper(&requests, "passed on");
        answer.output.blocking_send(DONE).expect("answer");
        wait(&client, second.run_id, |r| r.status == Status::Completed);
        let body = woken.body.to_string();
        assert!(
            body.contains("Include Firefox") && body.contains("Firefox too please"),
            "{body}"
        );

        // A coordinator is private, so its failure needs a message of its own.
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
        let last = spoken(&client, main, 5);
        assert_eq!(last.reply_to, Some(second.message_id));
        assert_eq!(last.text, " world");
    })
    .await;
}
