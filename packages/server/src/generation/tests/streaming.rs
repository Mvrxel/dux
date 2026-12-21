use super::*;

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
            "instructions": include_str!("../../../../agent/src/prompt/system.md").trim_end(),
            "input": [{"role":"user","content":"Hello"}],
            "tools": [{"type":"namespace","name":"dux","description":"Read the project and hand work over.",
                 "tools":[{"type":"custom","name":"code","description":dux_agent::RESPOND}]}],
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
