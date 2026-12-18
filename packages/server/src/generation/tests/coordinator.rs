use super::*;

#[tokio::test]
async fn fast_worker_wakes_one_private_coordinator_and_replies_to_the_original_message() {
    const DELEGATE: &str = r#"data: {"type":"response.completed","response":{"output":[{"type":"custom_tool_call","name":"code","namespace":"dux","status":"completed","call_id":"spawn","input":"await tasks.create({goal:'Fix login'}); const w=await agent.spawn({task:'Check login'}); await w.result(); return tasks.wait()"}]}}

"#;
    const FINISH: &str = r#"data: {"type":"response.completed","response":{"output":[{"type":"custom_tool_call","name":"code","namespace":"dux","status":"completed","call_id":"finish","input":"return tasks.complete({summary:'private diagnosis',reply:['Fixed login.','Safari passed.']})"}]}}

"#;
    fixture(|home, requests| {
        let client = Client::discover(home).expect("connect");
        let space = client.open_space(home, "login").expect("space").id;
        let run = client
            .chat(space)
            .send(&Prompt::new("test", "Check sign-in"))
            .expect("start");
        requests
            .recv_timeout(WAIT)
            .expect("coordinator")
            .output
            .blocking_send(DELEGATE)
            .expect("delegate");
        let pending = wait(&client, run.id, |r| r.status != Status::Generating);
        assert!(
            matches!(pending.status, Status::AwaitingApproval { .. }),
            "{pending:?}"
        );
        client.decide(run.id, true).expect("approve");
        let worker = requests.recv_timeout(WAIT).expect("worker");
        let task = client
            .tasks(space)
            .list()
            .expect("tasks")
            .pop()
            .expect("one task");
        let child = *task.workers.first().expect("worker");
        client
            .steer(space, child, Steer::new("Check Safari"))
            .expect("direct follow-up");
        assert_closed(&worker);
        requests
            .recv_timeout(WAIT)
            .expect("steered worker")
            .output
            .blocking_send(DONE)
            .expect("result");
        let wake = requests
            .recv_timeout(WAIT)
            .expect("coordinator resumes after fast child");
        assert!(
            wake.body.to_string().contains("agent.settled")
                && wake.body.to_string().contains("Check Safari"),
            "{}",
            wake.body
        );
        wake.output.blocking_send(FINISH).expect("finish task");
        let current = client.tasks(space).get(task.id).expect("task");
        wait(&client, current.coordinator.expect("coordinator"), |r| {
            r.status == Status::Completed
        });
        let done = client.tasks(space).get(task.id).expect("task");
        assert_eq!(done.state, dux_protocol::TaskState::Completed);
        assert_eq!(done.remaining_turns, 2);
        let snapshot = client.space(space, None).expect("public chat");
        let [first, a, b]: &[_; 3] = snapshot
            .messages
            .as_slice()
            .try_into()
            .expect("user and two public parts");
        assert_eq!(first.message.id, task.origin);
        assert_eq!(a.group_id, b.group_id);
        assert_ne!(a.message.id, b.message.id);
        assert_eq!(b.message.reply_to, Some(first.message.id));
        assert_eq!(a.task_ids, vec![task.id]);
        assert!(
            !serde_json::to_string(&snapshot.messages)
                .expect("public")
                .contains("private diagnosis")
        );
        let mut reply = Prompt::new("test", "Which browser?");
        reply.reply_to = Some(b.message.id);
        client.chat(space).send(&reply).expect("reply to part");
        let quoted = requests.recv_timeout(WAIT).expect("follow-up");
        assert!(quoted.body.to_string().contains(&b.message.id.to_string()));
        quoted.output.blocking_send(DONE).expect("done");
        assert!(requests.try_recv().is_err());
    })
    .await;
}

#[tokio::test]
async fn private_success_stays_out_of_public_messages_and_replay() {
    const SILENT: &str = r#"data: {"type":"response.completed","response":{"output":[{"type":"custom_tool_call","name":"code","namespace":"dux","status":"completed","call_id":"silent","input":"await tasks.create({goal:'Check settings',notify:'never'});return tasks.complete({summary:'Private evidence',reply:'Optional reply'})"}]}}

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
            .blocking_send(SILENT)
            .expect("complete");
        wait(&client, run.id, |r| r.status == Status::Completed);
        let after = client.home(space).expect("public history");
        while live.view().cursor.seq < after.cursor.seq {
            let frame = live.next_frame().expect("public change");
            let body = serde_json::to_string(&frame).expect("public JSON");
            assert!(!body.contains("Private evidence") && !body.contains("Optional reply"));
        }
        assert_eq!(live.view(), &after);
        assert_eq!(client.resume_live(&before).expect("replay").view(), &after);
        assert_eq!(after.history.len(), 1);
        assert!(after.active.is_empty());
        let page = client.space(space, None).expect("page");
        assert_eq!(page.messages.len(), 1);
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
