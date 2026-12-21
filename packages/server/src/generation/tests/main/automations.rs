use super::{
    auto::{FINISH, hand_over_from, spoken},
    checks::{CLEAR, brief},
    *,
};
use dux_protocol::{TaskState, automation::Outcome};

/// Saves two steps, repeats them every night and starts them now.
const SET_UP: &str = r#"data: {"type":"response.completed","response":{"status":"completed","output":[{"type":"custom_tool_call","name":"code","namespace":"dux","status":"completed","call_id":"setup","input":"const ref=await workflows.save({schemaVersion:1,name:'release-checks',steps:[{id:'build',agent:{task:'Build it'}},{id:'safari',needs:['build'],agent:{task:'Check Safari'}}]}); await schedules.create({workflow:ref,cron:'0 2 * * *',timezone:'Europe/Warsaw'}); await hooks.on({event:'check.finished',outcome:'failed',workflow:ref,scope:'space'}); await workflows.run(ref); return tasks.wait()"}]}}

"#;

#[tokio::test]
async fn a_conversation_runs_a_workflow_and_keeps_it_for_later() {
    fixture(|home, requests| {
        let client = Client::discover(home).expect("connect");
        let main = client.profile().expect("profile").main_space_id;
        let folder = tempfile::tempdir().expect("folder");
        client
            .set_folder(main, Some(folder.path()))
            .expect("choose a folder");
        let receipt = client
            .turn(main, &Turn::new("Check the release now and every night"))
            .expect("ask");
        let responder = requests.recv_timeout(WAIT).expect("responder");
        assert!(!responder.body.to_string().contains("schedules.create"));
        let first = hand_over_from(&client, &requests, &receipt, responder);
        assert!(first.body.to_string().contains("schedules.create"));
        first.output.blocking_send(SET_UP).expect("set up");

        // Each lasting or costly change is checked against what the user asked for.
        for operation in ["schedules.create", "hooks.on", "workflows.run"] {
            let check = requests.recv_timeout(WAIT).expect("safety check");
            let brief = brief(&check);
            assert!(brief.to_string().contains(operation), "{brief}");
            assert_eq!(
                brief.get("user_messages"),
                Some(&json!(["Check the release now and every night"]))
            );
            check.output.blocking_send(CLEAR).expect("clear");
        }

        let build = requests.recv_timeout(WAIT).expect("first step");
        assert!(build.body.to_string().contains("Build it"));
        let task = client
            .tasks(main)
            .list()
            .expect("tasks")
            .pop()
            .expect("one task");
        let steps = task
            .steps
            .iter()
            .map(|s| (s.id.as_str(), s.state.as_str()))
            .collect::<Vec<_>>();
        assert_eq!(steps, [("build", "running"), ("safari", "pending")]);
        build.output.blocking_send(DONE).expect("built");
        let safari = requests.recv_timeout(WAIT).expect("second step");
        assert!(safari.body.to_string().contains("Check Safari"));
        safari.output.blocking_send(DONE).expect("checked");
        let coordinator = requests.recv_timeout(WAIT).expect("coordinator resumes");
        coordinator.output.blocking_send(FINISH).expect("finish");
        let report = requests.recv_timeout(WAIT).expect("report");
        report.output.blocking_send(DONE).expect("answer");

        let start = Instant::now();
        loop {
            let task = client.tasks(main).get(task.id).expect("task");
            if task.state == TaskState::Completed {
                break;
            }
            assert!(start.elapsed() < WAIT, "unfinished: {task:?}");
            thread::sleep(Duration::from_millis(10));
        }
        let last = spoken(&client, main, 3);
        assert_eq!(last.reply_to, Some(receipt.message_id));
        let page = client.space(main, None).expect("page");
        assert!(page.needs_you.is_empty());

        let found = client.tasks(main).automations().expect("automations");
        let lines = found
            .sections
            .iter()
            // Skills come from the home folder of whoever runs this test.
            .filter(|s| s.key != "reusable")
            .flat_map(|s| &s.items)
            .map(|i| (i.title.as_str(), i.detail.as_str(), i.last))
            .collect::<Vec<_>>();
        assert_eq!(
            lines,
            [
                ("Release checks", "2 steps", Some(Outcome::Passed)),
                ("Release checks", "Every day at 02:00 (Europe/Warsaw)", None),
                ("CI fails", "Starts Release checks", None),
            ]
        );
        assert!(requests.try_recv().is_err());
    })
    .await;
}
