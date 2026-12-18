use super::*;
use dux_protocol::approval::{Choice, ProjectLink};
const PROPOSE: &str = r#"data: {"type":"response.completed","response":{"status":"completed","output":[{"type":"custom_tool_call","name":"code","namespace":"dux","status":"completed","call_id":"ask","input":"const here=await space.current();return tasks.propose({operation:'agent.spawn',helper:'analyst@1',task:'Check totals',sources:[here.messageId]})"}]}}

"#;

fn proposal(
    client: &Client,
    requests: &mpsc::Receiver<Request>,
    main: i64,
    script: &'static str,
) -> (Uuid, Choice) {
    let receipt = client
        .turn(main, &Turn::new("Compare these figures"))
        .expect("admit turn");
    requests
        .recv_timeout(WAIT)
        .expect("model request")
        .output
        .blocking_send(script)
        .expect("propose");
    let run = wait(client, receipt.run_id, |r| {
        !matches!(r.status, Status::Queued | Status::Generating)
    });
    let approval = match run.status {
        Status::AwaitingApproval { approval } => Some(approval),
        _ => None,
    }
    .expect("the proposal must wait for an explicit decision");
    let detail = client.approval(approval).expect("exact proposal");
    assert_eq!(detail.origin_id, receipt.message_id);
    assert_eq!(detail.attempt_id, receipt.attempt_id);
    assert!(run.draft.contains(&detail.target));
    (
        approval,
        Choice {
            request_id: Uuid::new_v4(),
            attempt_id: receipt.attempt_id,
            expected_revision: detail.revision,
            allow: true,
        },
    )
}

#[tokio::test]
async fn approvals_survive_restart_without_holding_a_provider_slot() {
    restarting_fixture(|home, requests, restart| {
        let client = Client::discover(home).expect("connect");
        let main = client.profile().expect("profile").main_space_id;
        let (id, choice) = proposal(&client, &requests, main, PROPOSE);
        for _ in 1..8 {
            proposal(&client, &requests, main, PROPOSE);
        }
        let question = client.turn(main, &Turn::new("yes")).expect("new question");
        requests
            .recv_timeout(WAIT)
            .expect("free slot")
            .output
            .blocking_send(DONE)
            .expect("reply");
        wait(&client, question.run_id, |r| r.status == Status::Completed);
        assert_eq!(
            client.space(main, None).expect("history").messages.len(),
            10
        );
        client.stop(home).expect("stop");
        restart.blocking_send(()).expect("restart");
        let start = Instant::now();
        while !home.join("server.json").exists() {
            assert!(start.elapsed() < WAIT);
            thread::sleep(Duration::from_millis(10));
        }
        let client = Client::discover(home).expect("reconnect");
        let detail = client.approval(id).expect("pending after restart");
        assert_eq!(detail.state, "pending");
        assert_eq!(
            client
                .pending_approvals(main)
                .expect("all pending requests")
                .len(),
            8
        );
        let mut stale = choice.clone();
        stale.expected_revision += 1;
        assert!(client.decide_approval(id, stale).is_err());
        let approved = client.decide_approval(id, choice.clone()).expect("approve");
        assert_eq!(
            client.decide_approval(id, choice.clone()).expect("retry"),
            approved
        );
        assert!(
            client
                .decide_approval(
                    id,
                    Choice {
                        request_id: Uuid::new_v4(),
                        allow: false,
                        ..choice
                    }
                )
                .is_err()
        );
        let private = requests.recv_timeout(WAIT).expect("one helper");
        assert_eq!(private.body.get("tools"), Some(&json!([])));
        assert!(private.body.to_string().contains("Compare these figures"));
        assert!(!private.body.to_string().contains("yes"));
        private.output.blocking_send(DONE).expect("private result");
        let follow = requests.recv_timeout(WAIT).expect("resume response");
        assert!(follow.body.to_string().contains("findings"));
        follow.output.blocking_send(DONE).expect("public result");
        let start = Instant::now();
        loop {
            let view = client.space(main, None).expect("messages");
            if view.messages.len() == 11 {
                assert_eq!(
                    view.messages.last().expect("result").message.reply_to,
                    Some(detail.origin_id)
                );
                break;
            }
            assert!(start.elapsed() < WAIT);
            thread::sleep(Duration::from_millis(10));
        }
        assert!(requests.try_recv().is_err());
    })
    .await;
}

#[tokio::test]
async fn project_access_requires_the_same_link_and_a_current_decision() {
    const READ: &str = r#"data: {"type":"response.completed","response":{"status":"completed","output":[{"type":"custom_tool_call","name":"code","namespace":"dux","status":"completed","call_id":"read","input":"const project=(await projects.list())[0]; return tasks.propose({operation:'project.read',projectId:project.id,path:'sample.txt'})"}]}}

"#;
    fixture(|home, requests| {
        let client = Client::discover(home).expect("connect");
        let main = client.profile().expect("profile").main_space_id;
        let directory = tempfile::tempdir().expect("project");
        fs::write(directory.path().join("sample.txt"), "Test fixture 321").expect("write fixture");
        let project_id = client
            .open_space(directory.path(), "Notes")
            .expect("project")
            .id;
        let link = |attached| {
            client
                .link_project(
                    main,
                    ProjectLink {
                        request_id: Uuid::new_v4(),
                        project_id,
                        attached,
                    },
                )
                .expect("link project")
        };
        assert_eq!(link(true).len(), 1);
        let (old, stale) = proposal(&client, &requests, main, READ);
        assert!(link(false).is_empty());
        link(true);
        assert!(client.decide_approval(old, stale).is_err());
        let revoked = requests.recv_timeout(WAIT).expect("revoked action");
        assert!(!revoked.body.to_string().contains("Test fixture 321"));
        revoked.output.blocking_send(DONE).expect("finish revoked");
        let (id, choice) = proposal(&client, &requests, main, READ);
        client.decide_approval(id, choice).expect("approve read");
        let answer = requests.recv_timeout(WAIT).expect("file evidence");
        assert!(
            answer.body.to_string().contains("Test fixture 321"),
            "{}",
            answer.body
        );
        answer.output.blocking_send(DONE).expect("reply");
    })
    .await;
}
