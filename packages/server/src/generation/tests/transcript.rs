//! Work goes on from its saved steps after a restart, a stop or a new instruction.

use super::*;
use dux_protocol::Approvals;

/// A model step that makes code calls, with the reasoning a provider returns next to them.
fn calls(sources: &[(&str, &str)]) -> &'static str {
    let mut output =
        vec![json!({"type":"reasoning","id":"rs","encrypted_content":"opaque","summary":[]})];
    output.extend(sources.iter().map(|(id, source)| {
        json!({"type":"custom_tool_call","id":format!("ctc_{id}"),"name":"code","namespace":"dux",
            "status":"completed","call_id":id,"input":source})
    }));
    let event =
        json!({"type":"response.completed","response":{"status":"completed","output":output}});
    Box::leak(format!("data: {event}\n\n").into_boxed_str())
}

/// Work that a coordinator does in a project.
struct Work {
    folder: tempfile::TempDir,
    space: i64,
    run: RunId,
}

impl Work {
    fn start(
        client: &Client,
        requests: &mpsc::Receiver<Request>,
        mode: Approvals,
        step: &'static str,
    ) -> Self {
        client.set_approvals(mode).expect("mode");
        let folder = tempfile::tempdir().expect("folder");
        fs::write(folder.path().join("note.txt"), "Cookie is dropped").expect("seed");
        let space = client.open_space(folder.path(), "dev").expect("space").id;
        let (run, request) = delegate(client, requests, space, "Fix the login");
        send(&request, step);
        Self { folder, space, run }
    }

    fn finish(&self, client: &Client, request: &Request) {
        send(
            request,
            calls(&[("finish", "return tasks.complete({summary:'Fixed'})")]),
        );
        wait(client, self.run, |r| r.status == Status::Completed);
    }

    fn read(&self, name: &str) -> String {
        fs::read_to_string(self.folder.path().join(name)).unwrap_or_default()
    }

    fn until(&self, name: &str) {
        let start = Instant::now();
        while self.read(name).is_empty() {
            assert!(start.elapsed() < WAIT, "{name} was never written");
            thread::sleep(Duration::from_millis(10));
        }
    }
}

fn next(requests: &mpsc::Receiver<Request>) -> (Request, Vec<Value>) {
    let request = requests.recv_timeout(WAIT).expect("model request");
    let input = request.body.get("input").and_then(Value::as_array).cloned();
    (request, input.expect("input items"))
}

fn send(request: &Request, text: &'static str) {
    request.output.blocking_send(text).expect("model output");
}

/// The result the model was given for one of its calls.
fn result(input: &[Value], call: &str) -> Value {
    input
        .iter()
        .filter(|item| item.get("type") == Some(&json!("custom_tool_call_output")))
        .find(|item| item.get("call_id") == Some(&json!(call)))
        .and_then(|item| item.get("output")?.as_str())
        .and_then(|text| serde_json::from_str(text).ok())
        .expect("a result for the call")
}

fn operations(result: &Value) -> Vec<(&str, &str)> {
    result
        .get("operations")
        .and_then(Value::as_array)
        .expect("operations")
        .iter()
        .filter_map(|op| Some((op.get("operation")?.as_str()?, op.get("state")?.as_str()?)))
        .collect()
}

#[tokio::test]
async fn restarts_continue_after_the_last_finished_step_and_never_run_it_again() {
    restarting_fixture(|home, requests, restart| {
        let mut client = Client::discover(home).expect("connect");
        let work = Work::start(
            &client,
            &requests,
            Approvals::Full,
            calls(&[(
                "c1",
                "await shell.exec('echo x >> ran.txt'); return (await fs.read('note.txt')).text",
            )]),
        );
        let (request, mut before) = next(&requests);
        // An open stream keeps the model answering until the server stops.
        let mut open = vec![request];
        assert_eq!(
            result(&before, "c1").get("value"),
            Some(&json!("Cookie is dropped"))
        );
        for _ in 0..2 {
            client = rerun(&client, home, &restart);
            let (request, input) = next(&requests);
            open.push(request);
            let added = input
                .strip_prefix(before.as_slice())
                .expect("the model sees everything exactly as before");
            let [told, context] =
                <&[Value; 2]>::try_from(added).expect("one note and the task as it is now");
            assert!(told.to_string().contains("the server restarted"), "{told}");
            assert!(dux_agent::transcript::is_context(context), "{context}");
            before = input;
        }
        client = rerun(&client, home, &restart);
        let (last, _) = next(&requests);
        work.finish(&client, &last);
        assert_eq!(work.read("ran.txt"), "x\n");
        let calls = client.code(work.space).calls(work.run).expect("calls");
        assert_eq!(calls.len(), 2, "one before the restarts and one to finish");
        let entry = client.entry(work.space, work.run).expect("activity");
        assert!(
            entry
                .activity
                .iter()
                .any(|a| a.text == "Continued after a restart from step 1"),
            "{:?}",
            entry.activity
        );
        assert!(requests.try_recv().is_err());
    })
    .await;
}

#[tokio::test]
async fn a_restart_inside_a_script_reports_what_happened_instead_of_repeating_it() {
    restarting_fixture(|home, requests, restart| {
        let client = Client::discover(home).expect("connect");
        let work = Work::start(
            &client,
            &requests,
            Approvals::Full,
            calls(&[
                (
                    "c1",
                    "await fs.read('note.txt'); await fs.write('a.txt','one'); await shell.exec('echo x >> ran.txt; sleep 30'); return 'done'",
                ),
                ("c2", "await shell.exec('echo y >> ran.txt'); return 1"),
            ]),
        );
        work.until("ran.txt");
        let client = rerun(&client, home, &restart);
        let (request, input) = next(&requests);
        let stopped = result(&input, "c1");
        assert_eq!(
            operations(&stopped),
            [
                ("fs.read · note.txt", "completed"),
                ("fs.write · a.txt", "completed"),
                ("shell.exec · echo x >> ran.txt; sleep 30", "uncertain"),
            ]
        );
        assert!(
            stopped
                .pointer("/operations/0/result")
                .is_some_and(|r| r.to_string().contains("Cookie is dropped")),
            "a finished read does not need repeating: {stopped}"
        );
        let untouched = result(&input, "c2").to_string();
        assert!(untouched.contains("before it started"), "{untouched}");
        work.finish(&client, &request);
        assert_eq!(work.read("ran.txt"), "x\n");
    })
    .await;
}

#[tokio::test]
async fn a_restart_drops_a_pending_question_and_the_effect_needs_a_new_decision() {
    const EFFECT: &str = "await shell.exec('echo x >> ran.txt'); return 1";
    restarting_fixture(|home, requests, restart| {
        let client = Client::discover(home).expect("connect");
        let work = Work::start(&client, &requests, Approvals::Ask, calls(&[("c1", EFFECT)]));
        let asks = |run: &Run| match run.status {
            Status::AwaitingApproval { approval } => Some(approval),
            _ => None,
        };
        let old = asks(&wait(&client, work.run, |r| asks(r).is_some())).expect("question");
        let client = rerun(&client, home, &restart);
        let (request, input) = next(&requests);
        assert_eq!(
            operations(&result(&input, "c1")),
            [("shell.exec · echo x >> ran.txt", "cancelled")]
        );
        let decide = |approval| {
            let allow = true;
            client.answer(work.run, dux_protocol::Decision { approval, allow })
        };
        assert!(decide(old).is_err(), "an old question cannot be answered");
        assert_eq!(work.read("ran.txt"), "");
        send(&request, calls(&[("c2", EFFECT)]));
        let new = asks(&wait(&client, work.run, |r| asks(r).is_some())).expect("question");
        decide(new).expect("allow");
        work.finish(&client, &next(&requests).0);
        assert_eq!(work.read("ran.txt"), "x\n");
    })
    .await;
}

#[tokio::test]
async fn an_instruction_waits_for_the_running_script_and_joins_the_next_step() {
    fixture(|home, requests| {
        let project = tempfile::tempdir().expect("project");
        let client = Client::discover(home).expect("connect");
        client.set_approvals(Approvals::Full).expect("full access");
        let space = client.open_space(project.path(), "dev").expect("space").id;
        let (worker, request) = delegate(&client, &requests, space, "Fix the login");
        send(
            &request,
            calls(&[(
                "c1",
                "await shell.exec('echo x > started.txt; until [ -e go ]; do sleep 0.02; done; echo y > ended.txt'); return tasks.complete({summary:'Fixed'})",
            )]),
        );
        let exists = |name: &str| project.path().join(name).exists();
        let start = Instant::now();
        while !exists("started.txt") {
            assert!(start.elapsed() < WAIT);
            thread::sleep(Duration::from_millis(10));
        }
        let steered = client
            .steer(space, worker, Steer::new("Also cover Safari"))
            .expect("steer");
        assert_eq!(steered.status, Status::Generating);
        assert!(requests.try_recv().is_err());
        assert!(!exists("ended.txt"));
        fs::write(project.path().join("go"), "").expect("let the command finish");
        let (request, input) = next(&requests);
        assert!(exists("ended.txt"), "the command was not cut off");
        let after = input
            .iter()
            .skip_while(|item| item.get("type") != Some(&json!("custom_tool_call_output")))
            .skip(1)
            .filter_map(|item| item.get("content")?.as_str())
            .collect::<Vec<_>>();
        let [refused, instruction, context] = <&[&str; 3]>::try_from(after.as_slice())
            .expect("two notes and the task as it is now");
        assert!(refused.contains("not applied"));
        assert_eq!(*instruction, "Also cover Safari");
        assert!(context.starts_with("Space context") && context.contains("Also cover Safari"));
        assert_eq!(
            client.tasks(space).list().expect("tasks").first().map(|t| t.state),
            Some(dux_protocol::TaskState::Active),
            "the early decision does not end the task"
        );
        send(
            &request,
            calls(&[("c2", "return tasks.complete({summary:'Fixed with Safari'})")]),
        );
        wait(&client, worker, |r| r.status == Status::Completed);
        let calls = client.code(space).calls(worker).expect("calls");
        assert!(calls.iter().all(|call| call.state == "completed"));
    })
    .await;
}

#[tokio::test]
async fn continuing_after_a_failure_keeps_the_steps_and_drops_refused_reasoning() {
    fixture(|home, requests| {
        let client = Client::discover(home).expect("connect");
        let step = calls(&[("c1", "await shell.exec('echo x >> ran.txt'); return 'kept'")]);
        let refused = step.replace("opaque", REFUSED_REASONING);
        let refused = Box::leak(refused.into_boxed_str());
        let work = Work::start(&client, &requests, Approvals::Full, refused);
        wait(&client, work.run, |r| r.status == Status::Failed);
        let (report, _) = next(&requests);
        send(&report, DONE);
        let tasks = client.tasks(work.space);
        let blocked = tasks.list().expect("tasks").remove(0);
        assert_eq!(blocked.state, dux_protocol::TaskState::Blocked);
        let control = dux_protocol::TaskControl {
            request_id: Uuid::new_v4(),
            expected_revision: blocked.revision,
            text: None,
        };
        let again = tasks.resume(blocked.id, &control).expect("continue");
        assert_eq!(tasks.resume(blocked.id, &control).expect("retry"), again);
        let (request, input) = next(&requests);
        assert_eq!(result(&input, "c1").get("value"), Some(&json!("kept")));
        assert!(
            input
                .iter()
                .all(|item| item.get("encrypted_content").is_none())
        );
        let mut notes = input.iter().rev();
        assert!(notes.next().is_some_and(dux_agent::transcript::is_context));
        let told = notes.next().expect("a note").to_string();
        assert!(
            told.contains("this task stopped and now continues"),
            "{told}"
        );
        send(
            &request,
            calls(&[("finish", "return tasks.complete({summary:'Fixed'})")]),
        );
        let start = Instant::now();
        while tasks.list().expect("tasks").remove(0).state != dux_protocol::TaskState::Completed {
            assert!(start.elapsed() < WAIT, "the task never finished");
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(work.read("ran.txt"), "x\n");
        assert!(requests.try_recv().is_err());
    })
    .await;
}
