use super::{DONE, HELLO, WAIT, attempt, fixture, rerun, restarting_fixture, wait};
use dux_client::{Client, live::Live};
use dux_protocol::{Control, Prompt, Status, Steer};

pub(super) fn catch_up(live: &mut Live, client: &Client) {
    let current = client.home(live.view().focus).expect("current view");
    while live.view().cursor.seq < current.cursor.seq {
        live.update().expect("next committed change");
    }
    assert_eq!(live.view(), &current);
}

#[tokio::test]
async fn a_disconnected_reader_catches_up_without_repeating_the_request() {
    fixture(|home, requests| {
        let client = Client::discover(home).expect("local server");
        let space = client.open_space(home, "chat").expect("space").id;
        let mut live = client.live(space).expect("initial handshake");
        let prompt = Prompt::new("test", "Read the note");
        let run = client.chat(space).send(&prompt).expect("start");
        let call = requests.recv_timeout(WAIT).expect("provider request");
        catch_up(&mut live, &client);
        assert_eq!(
            live.view().history.last().expect("sent message").request_id,
            Some(prompt.request_id)
        );
        let first = live.view().active.first().expect("active reply");
        assert_eq!(first.attempt_id, attempt(&run));
        call.output
            .blocking_send(
                "data: {\"type\":\"response.output_text.delta\",\"delta\":\"Zażółć 🦆\"}\n\n",
            )
            .expect("prefix");
        live.update().expect("live prefix");
        assert_eq!(
            live.view().active.first().expect("preview").message.text,
            "Zażółć 🦆"
        );
        let cached = live.into_view();
        call.output
            .blocking_send(DONE)
            .expect("finish without subscriber");
        wait(&client, run.id, |r| r.status == Status::Completed);
        let final_view = client.home(space).expect("final view");
        let mut stale = cached.clone();
        stale
            .active
            .first_mut()
            .expect("cached preview")
            .message
            .text
            .clear();
        assert_eq!(
            client
                .resume_live(&stale)
                .expect("repair an invalid offset")
                .view(),
            &final_view
        );
        let resumed = client.resume_live(&cached).expect("resume");
        assert_eq!(resumed.view(), &final_view);
        assert!(final_view.active.is_empty());
        assert_eq!(
            final_view.history.last().expect("answer").message.text,
            "Zażółć 🦆 world"
        );
        let same = client
            .resume_live(&resumed.into_view())
            .expect("no new changes");
        assert_eq!(same.view(), &final_view);
        assert!(requests.try_recv().is_err());
    })
    .await;
}

#[tokio::test]
async fn switching_steering_and_cancelling_cannot_restore_an_old_preview() {
    fixture(|home, requests| {
        let client = Client::discover(home).expect("server");
        let a = client.open_space(home, "a").expect("first space").id;
        let mut live = client.live(a).expect("connected");
        let b = client.open_space(home, "b").expect("second space").id;
        catch_up(&mut live, &client);
        let run = client
            .chat(a)
            .send(&Prompt::new("test", "Private to a"))
            .expect("start");
        let first = requests.recv_timeout(WAIT).expect("first attempt");
        first.output.blocking_send(HELLO).expect("send prefix");
        wait(&client, run.id, |r| {
            r.chat.as_ref().is_some_and(|c| c.answer() == "Hello")
        });
        catch_up(&mut live, &client);
        let cached = live.view().clone();
        let other = live.select(b).expect("switch on the same connection");
        assert!(other.history.is_empty() && other.active.is_empty());
        let mut wrong = cached.clone();
        wrong.focus = b;
        assert_eq!(client.resume_live(&wrong).expect("new scope").view(), other);
        assert_eq!(live.select(a).expect("return"), &cached);
        let next = client
            .chat(a)
            .steer(run.id, &Steer::new("Now change it"))
            .expect("steer");
        catch_up(&mut live, &client);
        let active = live.view().active.first().expect("same preview");
        assert_eq!(active.message.text, "Hello");
        first.output.blocking_send(DONE).expect("finish the answer");
        let _call = requests.recv_timeout(WAIT).expect("next step");
        catch_up(&mut live, &client);
        let active = live.view().active.first().expect("new preview");
        assert_eq!(active.attempt_id, attempt(&next));
        assert!(active.message.text.is_empty());
        let said = live.view().history.iter().map(|p| p.message.text.as_str());
        assert_eq!(
            said.collect::<Vec<_>>(),
            ["Private to a", "Now change it", "Hello world"]
        );
        client
            .chat(a)
            .cancel(run.id, &Control::new(attempt(&next)))
            .expect("cancel");
        catch_up(&mut live, &client);
        assert!(live.view().active.is_empty());
        assert_eq!(
            client
                .resume_live(&cached)
                .expect("catch up across replacement")
                .view(),
            live.view()
        );
    })
    .await;
}

#[tokio::test]
async fn a_restart_keeps_public_history_and_replaces_the_unfinished_preview() {
    restarting_fixture(|home, requests, restart| {
        let client = Client::discover(home).expect("server");
        let space = client.open_space(home, "default").expect("space").id;
        let run = client
            .chat(space)
            .send(&Prompt::new("test", "Question"))
            .expect("start");
        let call = requests.recv_timeout(WAIT).expect("provider");
        call.output.blocking_send(HELLO).expect("partial text");
        wait(&client, run.id, |r| {
            r.chat.as_ref().is_some_and(|c| c.answer() == "Hello")
        });
        let live = client.live(space).expect("connected during shutdown");
        let old = attempt(&run);
        let client = rerun(&client, home, &restart);
        let again = requests.recv_timeout(WAIT).expect("continued by itself");
        let recovered = client.resume_live(&live.into_view()).expect("recover");
        assert_eq!(recovered.view().history.len(), 1);
        assert_eq!(recovered.view(), &client.home(space).expect("new view"));
        let preview = recovered.view().active.first().expect("a fresh preview");
        assert!(preview.message.text.is_empty() && preview.attempt_id != old);
        assert_eq!(recovered.view().active.len(), 1);
        again.output.blocking_send(DONE).expect("finish");
        wait(&client, run.id, |r| r.status == Status::Completed);
        assert!(requests.try_recv().is_err());
    })
    .await;
}

#[tokio::test]
async fn closing_an_idle_subscription_interrupts_the_read_without_stopping_the_server() {
    fixture(|home, _requests| {
        let client = Client::discover(home).expect("live server");
        let space = client.open_space(home, "default").expect("space").id;
        let mut live = client.live(space).expect("subscription");
        let stop = live.interrupt_handle().expect("read interrupter");
        let (tx, rx) = std::sync::mpsc::channel();
        let thread = std::thread::spawn(move || {
            tx.send(live.update().is_err()).expect("read result");
        });
        stop().expect("close the socket");
        assert!(
            rx.recv_timeout(WAIT)
                .expect("interrupt without a heartbeat")
        );
        thread.join().expect("reader stopped");
        client.health().expect("unrelated connection");
    })
    .await;
}
