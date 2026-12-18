use super::*;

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

#[tokio::test]
async fn steering_during_code_approval_retires_the_worker_and_its_decision() {
    const EFFECT: &str = r#"data: {"type":"response.completed","response":{"output":[{"type":"custom_tool_call","name":"code","namespace":"dux","status":"completed","call_id":"c2","input":"return await shell.exec('touch unwanted')"}]}}

"#;
    fixture(|home, requests| {
        let project = tempfile::tempdir().expect("project");
        let client = Client::discover(home).expect("client");
        let space = client.open_space(project.path(), "work").expect("space").id;
        let other = client
            .open_space(project.path(), "other")
            .expect("second space")
            .id;
        let mut live = client.live(space).expect("approval updates");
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
        live::catch_up(&mut live, &client);
        assert_eq!(live.view().needs_input, 1);
        assert_eq!(client.home(other).expect("other space").needs_input, 0);
        assert!(
            !serde_json::to_string(live.view())
                .expect("public JSON")
                .contains("unwanted")
        );
        let next = client
            .steer(space, run.id, Steer::new("Only read the report"))
            .expect("replace");
        live::catch_up(&mut live, &client);
        assert_eq!(live.view().needs_input, 0);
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
