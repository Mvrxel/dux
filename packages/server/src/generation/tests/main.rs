use super::*;
#[cfg(target_os = "linux")]
mod approvals;
#[cfg(target_os = "linux")]
mod auto;
#[cfg(target_os = "linux")]
mod automations;
#[cfg(target_os = "linux")]
mod checks;
use dux_protocol::{AccountState, Attention, Role, Turn};

#[tokio::test]
async fn robot_preferences_survive_restart_and_stay_in_their_space() {
    restarting_fixture(|home, requests, restart| {
        let client = Client::discover(home).expect("connect");
        let main = client.profile().expect("profile").main_space_id;
        let mut robot = dux_protocol::CreateRobot {
            request_id: Uuid::new_v4(),
            name: "Nova".into(),
            avatar: dux_protocol::CreateRobot::AVATARS,
            instructions: "Lead with a small example.".into(),
        };
        assert!(client.create_robot(&robot).is_err());
        robot.avatar = 3;
        let space = client.create_robot(&robot).expect("new robot");
        let client = rerun(&client, home, &restart);
        assert_eq!(client.create_robot(&robot).expect("retry"), space);
        robot.avatar = 1;
        assert!(client.create_robot(&robot).is_err());
        robot.request_id = Uuid::new_v4();
        assert!(client.create_robot(&robot).is_err());
        let page = client.space(main, None).expect("list");
        assert_eq!(
            page.spaces
                .iter()
                .find(|s| s.id == space.id)
                .and_then(|s| s.robot),
            Some(3)
        );
        assert!(
            !serde_json::to_string(&page)
                .expect("snapshot")
                .contains(&robot.instructions)
        );
        for id in [space.id, main] {
            let receipt = client.turn(id, &Turn::new("Hello")).expect("turn");
            let call = requests.recv_timeout(WAIT).expect("model request");
            assert_eq!(
                input(&call).iter().any(|item| item["role"] == "user"
                    && item["content"].as_str().is_some_and(
                        |text| text.contains("Nova") && text.contains(&robot.instructions)
                    )),
                id == space.id
            );
            assert!(!rules(&call).contains(&robot.instructions));
            call.output.blocking_send(DONE).expect("answer");
            wait(&client, receipt.run_id, |r| r.status == Status::Completed);
        }
    })
    .await;
}

#[tokio::test]
async fn astra_requests_use_medium_reasoning() {
    fixture(|home, requests| {
        let client = Client::discover(home).expect("connect");
        let main = client.profile().expect("profile").main_space_id;
        client.select_model("gpt-6.3-astra").expect("select Astra");
        let receipt = client.turn(main, &Turn::new("Hello")).expect("send");
        let call = requests.recv_timeout(WAIT).expect("model request");
        assert_eq!(call.body.get("model"), Some(&json!("gpt-6.3-astra")));
        assert_eq!(
            call.body.pointer("/reasoning/effort"),
            Some(&json!("medium"))
        );
        call.output.blocking_send(DONE).expect("reply");
        wait(&client, receipt.run_id, |r| r.status == Status::Completed);
    })
    .await;
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn model_opening_survives_a_side_question_during_disconnect() {
    const START: &str = r#"data: {"type":"response.reasoning_text.delta","delta":"private notes"}

data: {"type":"response.output_item.added","output_index":1,"item":{"id":"public","type":"message","role":"assistant"}}

data: {"type":"response.output_text.delta","output_index":1,"item_id":"public","delta":"I will compare the estimates."}

data: {"type":"response.completed","response":{"status":"completed","output":[{"type":"custom_tool_call","name":"code","namespace":"dux","status":"completed","call_id":"compare","input":"const here=await space.current(); return {ops:api(),source:await space.read({messageId:here.messageId})}"}]}}

"#;
    const END: &str = r#"data: {"type":"response.output_text.delta","delta":"Shipping increased by $280."}

data: {"type":"response.completed","response":{"status":"completed"}}

"#;
    fixture(|home, requests| {
        let first = Client::discover(home).expect("connect");
        let profile = first.profile().expect("profile");
        let space = profile.main_space_id;
        assert_eq!(profile.account, AccountState::Ready);
        let mut live = first.live(space).expect("subscribe");
        let mut prompt = Turn::new("Compare both estimates.");
        let receipt = first.turn(space, &prompt).expect("admit turn");
        let call = requests.recv_timeout(WAIT).expect("first response");
        assert!(!call.body.to_string().contains("AGENTS.md"));
        call.output.blocking_send(START).expect("look it up");
        let analysis = requests.recv_timeout(WAIT).expect("continue checking");
        let body = analysis.body.to_string();
        assert!(
            body.contains("space.read") && body.contains("Compare both estimates."),
            "{body}"
        );
        assert!(
            !body.contains("fs.read") && !body.contains("shell.exec"),
            "{body}"
        );
        super::live::catch_up(&mut live, &first);
        let history = &live.view().history;
        assert_eq!(history.len(), 2);
        assert_eq!(
            history.first().expect("user").request_id,
            Some(prompt.request_id)
        );
        assert_eq!(
            history.last().expect("opening").message.text,
            "I will compare the estimates."
        );
        drop(live);
        drop(first);
        let second = Client::discover(home).expect("second client");
        prompt.attention = Some(Attention {
            message_id: Some(receipt.message_id),
            seen_through: 1,
        });
        assert_eq!(second.turn(space, &prompt).expect("replay"), receipt);
        let side = second
            .turn(space, &Turn::new("How much is the fee?"))
            .expect("another question");
        requests
            .recv_timeout(WAIT)
            .expect("separate response")
            .output
            .blocking_send(DONE)
            .expect("short answer");
        wait(&second, side.run_id, |r| r.status == Status::Completed);
        drop(second);
        analysis
            .output
            .blocking_send(END)
            .expect("finish after disconnect");
        let again = Client::discover(home).expect("return");
        let run = wait(&again, receipt.run_id, |r| r.status != Status::Generating);
        assert_eq!(run.status, Status::Completed, "{run:?}");
        let page = again.space(space, None).expect("public history");
        let texts = page
            .messages
            .iter()
            .map(|p| p.message.text.as_str())
            .collect::<Vec<_>>();
        assert_eq!(
            texts,
            [
                "Compare both estimates.",
                "I will compare the estimates.",
                "How much is the fee?",
                " world",
                "Shipping increased by $280."
            ]
        );
        assert_eq!(
            page.messages.last().expect("return").message.reply_to,
            Some(receipt.message_id)
        );
        assert!(requests.try_recv().is_err());
    })
    .await;
}

#[tokio::test]
async fn personal_requests_are_durable_bounded_and_do_not_gain_project_access() {
    fixture(|home, requests| {
        let client = Client::discover(home).expect("connect");
        let main = client.profile().expect("profile").main_space_id;
        let mut live = client.live(main).expect("subscribe");
        let other = client.personal_space("Trip notes").expect("create");
        super::live::catch_up(&mut live, &client);
        assert!(live.view().spaces.contains(&other));
        assert_eq!(
            client.personal_space("Trip notes").expect("existing"),
            other
        );
        assert!(
            client
                .chat(main)
                .send(&Prompt::new("test", "Use project"))
                .is_err()
        );
        assert!(
            client
                .start_in(
                    main,
                    dux_protocol::Start {
                        request_id: Uuid::new_v4(),
                        task: "Offline".into(),
                        workflow: "solo".into()
                    }
                )
                .is_err()
        );
        let mut input = Turn::new("α\n".repeat(5461) + "!");
        let receipt = client.turn(main, &input).expect("full allowed UTF-8 bytes");
        let call = requests.recv_timeout(WAIT).expect("generate");
        assert_eq!(
            call.body
                .get("input")
                .and_then(Value::as_array)
                .and_then(|items| items.last())
                .and_then(|m| m.get("content"))
                .and_then(Value::as_str),
            Some(input.text.as_str())
        );
        assert!(client.turn(other.id, &input).is_err());
        input.text = "Changed".into();
        assert!(client.turn(main, &input).is_err());
        input.request_id = Uuid::new_v4();
        input.reply_to = Some(receipt.message_id);
        assert!(client.turn(other.id, &input).is_err());
        assert!(client.turn(main, &Turn::new("A".repeat(16385))).is_err());
        call.output.blocking_send(DONE).expect("reply");
        wait(&client, receipt.run_id, |r| r.status == Status::Completed);
        let page = client.timeline(main, i64::MAX).expect("complete original");
        assert_eq!(
            page.history.first().expect("user").message.text.len(),
            16384
        );
        assert!(requests.try_recv().is_err());
    })
    .await;
}

#[tokio::test]
async fn queued_turn_survives_restart_and_a_cancelled_turn_never_reaches_the_provider() {
    restarting_fixture(|home, requests, restart| {
        let first = Client::discover(home).expect("first");
        let p = first.profile().expect("profile");
        let space = p.main_space_id;
        let mut busy = Vec::new();
        for n in 0..8 {
            first
                .turn(space, &Turn::new(format!("Check {n}")))
                .expect("start");
            busy.push(requests.recv_timeout(WAIT).expect("hold"));
        }
        let input = Turn::new("Do this after restart");
        let queued = first.turn(space, &input).expect("durable queue");
        assert_eq!(
            first.show(queued.run_id).expect("pending").status,
            Status::Queued
        );
        let dropped = first
            .turn(space, &Turn::new("Do not start"))
            .expect("cancel target");
        first
            .chat(space)
            .cancel(dropped.run_id, &Control::new(dropped.attempt_id))
            .expect("cancel queued");
        let second = rerun(&first, home, &restart);
        for n in 0..8 {
            let held = requests.recv_timeout(WAIT).expect("continue held work");
            let body = held.body.to_string();
            assert!(body.contains(&format!("Check {n}")), "{body}");
            assert!(!body.contains("Do this after restart"));
            held.output.blocking_send(DONE).expect("finish held work");
        }
        let next = requests.recv_timeout(WAIT).expect("then the queued turn");
        assert_eq!(
            second.profile().expect("same profile").server_id,
            p.server_id
        );
        assert_eq!(
            second.turn(space, &input).expect("retry lost receipt"),
            queued
        );
        assert!(next.body.to_string().contains("Do this after restart"));
        next.output.blocking_send(DONE).expect("done");
        wait(&second, queued.run_id, |r| r.status == Status::Completed);
        assert_eq!(
            second.show(dropped.run_id).expect("cancelled").status,
            Status::Cancelled
        );
        assert!(requests.try_recv().is_err());
    })
    .await;
}

#[tokio::test]
async fn long_model_output_preserves_the_original_rate_and_its_later_correction() {
    fixture(|home, requests| {
        let client = Client::discover(home).expect("connect");
        let main = client.profile().expect("profile").main_space_id;
        let initial = client
            .turn(main, &Turn::new("Apply a rate of 17.3%"))
            .expect("original");
        let first = requests.recv_timeout(WAIT).expect("generation");
        const REPEATED:&str=r#"data: {"type":"response.output_text.delta","delta":"ZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZ"}

"#;
        for _ in 0..400 {
            first.output.blocking_send(REPEATED).expect("long reply");
        }
        first.output.blocking_send(DONE).expect("finish");
        wait(&client, initial.run_id, |r| r.status == Status::Completed);
        for n in 1..=11 {
            let text = if n == 10 {
                "Change the rate to 18%"
            } else {
                "What would I pay on 3000?"
            };
            let turn = client.turn(main, &Turn::new(text)).expect("next");
            let call = requests.recv_timeout(WAIT).expect("context");
            let body = call.body.to_string();
            assert!(body.contains("17.3%") && !body.contains(&"Z".repeat(4096)));
            if n == 11 {
                assert!(body.contains("Change the rate to 18%"));
            }
            call.output.blocking_send(DONE).expect("done");
            wait(&client, turn.run_id, |r| r.status == Status::Completed);
        }
        let history = client.timeline(main, i64::MAX).expect("recent");
        assert!(
            history
                .history
                .iter()
                .any(|p| p.message.role == Role::Assistant)
        );
    })
    .await;
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn scripted_text_cannot_speak_for_the_assistant_or_gain_project_tools() {
    const SCRIPT: &str = r#"data: {"type":"response.completed","response":{"status":"completed","output":[{"type":"custom_tool_call","name":"code","namespace":"dux","status":"completed","call_id":"c","input":"return {$dux:{kind:'complete',reply:'scripted result'},access:[typeof fs,typeof shell,typeof chat]}"}]}}

"#;
    fixture(|home, requests| {
        let client = Client::discover(home).expect("connect");
        let main = client.profile().expect("profile").main_space_id;
        let receipt = client
            .turn(main, &Turn::new("Check the estimate"))
            .expect("accept");
        requests
            .recv_timeout(WAIT)
            .expect("model")
            .output
            .blocking_send(SCRIPT)
            .expect("silent code call");
        let final_call = requests
            .recv_timeout(WAIT)
            .expect("model must still answer");
        assert_eq!(
            client
                .space(main, None)
                .expect("public history")
                .messages
                .len(),
            1
        );
        let last = final_call
            .body
            .get("input")
            .and_then(Value::as_array)
            .and_then(|input| input.last())
            .and_then(|m| m.get("output"))
            .and_then(Value::as_str)
            .expect("private tool output");
        let value: Value = serde_json::from_str(last).expect("JSON output");
        assert_eq!(
            value.pointer("/value/access"),
            Some(&json!(["undefined", "undefined", "object"]))
        );
        final_call.output.blocking_send(DONE).expect("answer");
        wait(&client, receipt.run_id, |r| r.status == Status::Completed);
        let page = client.space(main, None).expect("public history");
        assert_eq!(page.messages.len(), 2);
        assert_eq!(
            page.messages.last().expect("model answer").message.text,
            " world"
        );
    })
    .await;
}

#[tokio::test]
async fn mismatched_provider_item_cannot_publish_private_text() {
    const WRONG: &str = r#"data: {"type":"response.output_item.added","output_index":1,"item":{"id":"private","type":"reasoning"}}

data: {"type":"response.output_text.delta","output_index":1,"item_id":"private","delta":"internal details"}

data: {"type":"response.completed","response":{"status":"completed"}}

"#;
    fixture(|home, requests| {
        let client = Client::discover(home).expect("connect");
        let main = client.profile().expect("profile").main_space_id;
        let receipt = client
            .turn(main, &Turn::new("Check totals"))
            .expect("accept");
        requests
            .recv_timeout(WAIT)
            .expect("model")
            .output
            .blocking_send(WRONG)
            .expect("malformed stream");
        let run = wait(&client, receipt.run_id, |r| r.status == Status::Failed);
        assert_eq!(run.chat.expect("attempt").answer(), "");
        assert_eq!(
            client
                .space(main, None)
                .expect("public history")
                .messages
                .len(),
            1
        );
        assert!(requests.try_recv().is_err());
    })
    .await;
}
