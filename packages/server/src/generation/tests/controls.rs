use super::*;

#[tokio::test]
async fn steering_and_stale_controls_are_isolated_to_the_selected_task() {
    fixture(|home, requests| {
        let first = Client::discover(home).expect("first client");
        let second = Client::discover(home).expect("second client");
        let space = first.open_space(home, "dev").expect("dev").id;
        let qa = first.open_space(home, "qa").expect("qa").id;
        let dev = first.chat(space);
        let login = dev
            .send(&Prompt::new("test", "Check login"))
            .expect("login");
        let old = requests.recv_timeout(WAIT).expect("first model call");
        old.output.blocking_send(HELLO).expect("login partial");
        wait(&second, login.id, |run| {
            run.chat.as_ref().is_some_and(|c| c.answer() == "Hello")
        });
        let build = dev
            .send(&Prompt::new("test", "Build duration?"))
            .expect("independent question");
        let other = requests.recv_timeout(WAIT).expect("build model call");
        let side = other.body.to_string();
        assert!(side.contains("in_flight") && side.contains("Check login"));
        assert!(
            !side.contains("Hello"),
            "Partial text must stay out of side questions"
        );
        let instruction = Steer::new("Include Safari");
        assert!(second.chat(qa).steer(login.id, &instruction).is_err());
        let next = second
            .chat(space)
            .steer(login.id, &instruction)
            .expect("steered");
        assert_eq!(next.id, login.id);
        assert_ne!(attempt(&login), attempt(&next));
        let updated = requests.recv_timeout(WAIT).expect("replacement");
        assert_closed(&old);
        assert_eq!(
            updated.body.get("input"),
            Some(&json!([
                {"role":"user","content":"Check login"},
                {"role":"user","content":"Include Safari"}
            ]))
        );
        assert_eq!(
            dev.steer(login.id, &instruction).expect("steer retry"),
            next
        );
        assert!(
            dev.cancel(login.id, &Control::new(attempt(&login)))
                .is_err()
        );
        let cancel = Control::new(attempt(&next));
        let cancelled = dev.cancel(login.id, &cancel).expect("cancel active stream");
        assert_eq!(cancelled.status, Status::Cancelled);
        assert_closed(&updated);
        assert_eq!(
            dev.cancel(login.id, &cancel).expect("cancel retry"),
            cancelled
        );
        assert_eq!(
            second.show(build.id).expect("independent task").status,
            Status::Generating
        );
        other
            .output
            .blocking_send(DONE)
            .expect("finish independent question");
        wait(&first, build.id, |run| run.status == Status::Completed);
        let resume = Control::new(attempt(&cancelled));
        let resumed = dev.resume(login.id, &resume).expect("explicit resume");
        assert_eq!(
            dev.resume(login.id, &resume).expect("retry resume"),
            resumed
        );
        assert_eq!(
            dev.cancel(login.id, &cancel).expect("old cancel retry"),
            resumed
        );
        assert!(
            dev.cancel(login.id, &Control::new(attempt(&cancelled)))
                .is_err()
        );
        let final_call = requests.recv_timeout(WAIT).expect("resumed call");
        assert_eq!(final_call.body.get("input"), updated.body.get("input"));
        final_call.output.blocking_send(DONE).expect("finish");
        let finished = wait(&first, login.id, |r| r.status == Status::Completed);
        let chat = finished.chat.expect("answer");
        assert_eq!(chat.answer(), " world");
        assert_eq!(chat.messages.len(), 3);
        assert_eq!(
            chat.messages.last().expect("answer").reply_to,
            chat.messages.get(1).map(|m| m.id)
        );
        assert!(dev.steer(login.id, &Steer::new("Too late")).is_err());
        assert!(requests.try_recv().is_err());
    })
    .await;
}

#[tokio::test]
async fn restart_keeps_partial_text_and_requires_an_explicit_resume() {
    restarting_fixture(|home, requests, restart| {
        let first = Client::discover(home).expect("first server");
        let space = first.open_space(home, "dev").expect("space").id;
        let prompt = Prompt::new("test", "Long task");
        let task = first.chat(space).send(&prompt).expect("start");
        let call = requests.recv_timeout(WAIT).expect("stream");
        call.output.blocking_send(HELLO).expect("partial");
        wait(&first, task.id, |r| {
            r.chat.as_ref().is_some_and(|c| c.answer() == "Hello")
        });
        first.stop(home).expect("stop mid-stream");
        restart.blocking_send(()).expect("start second server");
        let start = Instant::now();
        while !home.join("server.json").exists() {
            assert!(start.elapsed() < WAIT, "restart timed out");
            thread::sleep(Duration::from_millis(10));
        }
        let second = Client::discover(home).expect("new server");
        let interrupted = second.chat(space).send(&prompt).expect("repeat request");
        assert_eq!(interrupted.status, Status::Interrupted);
        assert_eq!(interrupted.chat.as_ref().expect("chat").answer(), "Hello");
        assert!(requests.try_recv().is_err());
        let control = Control::new(attempt(&interrupted));
        let replacement = second
            .chat(space)
            .resume(task.id, &control)
            .expect("resume");
        assert_ne!(attempt(&replacement), attempt(&task));
        let new_call = requests.recv_timeout(WAIT).expect("new stream");
        new_call.output.blocking_send(DONE).expect("finish");
        wait(&second, task.id, |r| r.status == Status::Completed);
        assert!(requests.try_recv().is_err());
    })
    .await;
}

#[tokio::test]
async fn full_capacity_allows_replay_and_releases_a_slot_on_cancellation() {
    fixture(|home, requests| {
        let client = Client::discover(home).expect("client");
        let space = client.open_space(home, "busy").expect("space").id;
        let chat = client.chat(space);
        let mut active = Vec::new();
        for index in 0..8 {
            let input = Prompt::new("test", format!("Question {index}"));
            let run = chat.send(&input).expect("available stream slot");
            let request = requests.recv_timeout(WAIT).expect("model called");
            active.push((input, run, request));
        }
        let (input, run, request) = active.pop().expect("last active stream");
        assert_eq!(chat.send(&input).expect("replay at capacity").id, run.id);
        let next = Prompt::new("test", "Another question");
        let busy = chat.send(&next).expect_err("no free streams");
        assert!(busy.to_string().starts_with("503"), "{busy}");
        assert!(requests.try_recv().is_err());
        let stopped = chat
            .cancel(run.id, &Control::new(attempt(&run)))
            .expect("release one slot");
        assert_closed(&request);
        let replacement = chat.send(&next).expect("retry after cancellation");
        let call = requests.recv_timeout(WAIT).expect("replacement stream");
        let resume = Control::new(attempt(&stopped));
        let busy = chat
            .resume(run.id, &resume)
            .expect_err("resume also needs a slot");
        assert!(busy.to_string().starts_with("503"), "{busy}");
        call.output.blocking_send(DONE).expect("finish replacement");
        wait(&client, replacement.id, |run| {
            run.status == Status::Completed
        });
        chat.resume(run.id, &resume)
            .expect("retry resume when a slot is free");
        requests
            .recv_timeout(WAIT)
            .expect("resumed stream")
            .output
            .blocking_send(DONE)
            .expect("finish retry");
        for (_, _, request) in active {
            request
                .output
                .blocking_send(DONE)
                .expect("finish remaining stream");
        }
    })
    .await;
}
