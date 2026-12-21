//! A provider reuses what it has already read up to the first difference. These tests keep the
//! beginning of a request the same from one request to the next.

use super::*;
use dux_protocol::Turn;

fn say(client: &Client, requests: &mpsc::Receiver<Request>, space: i64, text: &str) -> Request {
    let sent = client.turn(space, &Turn::new(text)).expect("send");
    let request = requests.recv_timeout(WAIT).expect("model request");
    request.output.blocking_send(DONE).expect("reply");
    wait(client, sent.run_id, |r| r.status == Status::Completed);
    request
}

#[tokio::test]
async fn the_next_message_repeats_the_last_request_up_to_its_message() {
    fixture(|home, requests| {
        let client = Client::discover(home).expect("connect");
        let main = client.profile().expect("profile").main_space_id;
        let mut before: Option<Request> = None;
        let mut contexts = 0;
        for n in 0..6 {
            let text = format!("Plan the trip, part {n}");
            let request = say(&client, &requests, main, &text);
            let items = input(&request);
            let asked = items
                .iter()
                .position(|item| item.get("content") == Some(&json!(text)))
                .expect("the message");
            let (_, after) = items.split_at(asked + 1);
            for item in after {
                // A user message here would end what the provider keeps, and it differs next time.
                assert_ne!(item.get("role"), Some(&json!("user")), "{item}");
                if dux_agent::transcript::is_context(item) {
                    assert_eq!(item.get("phase"), Some(&json!("commentary")));
                    contexts += 1;
                }
            }
            if let Some(before) = &before {
                let last = input(before);
                let kept = last
                    .iter()
                    .rposition(|item| item.get("role") == Some(&json!("user")))
                    .expect("the last message");
                assert!(items.starts_with(last.split_at(kept + 1).0), "{items:?}");
                assert_eq!(request.session, before.session);
            }
            before = Some(request);
        }
        assert!(contexts >= 4, "related messages come along: {contexts}");
    })
    .await;
}

#[tokio::test]
async fn a_conversation_keeps_its_name_after_a_restart_and_shares_it_with_no_other_space() {
    restarting_fixture(|home, requests, restart| {
        let client = Client::discover(home).expect("connect");
        let main = client.profile().expect("profile").main_space_id;
        let other = client.personal_space("Trip").expect("space").id;
        let first = say(&client, &requests, main, "Hello").session;
        assert!(Uuid::parse_str(&first).is_ok(), "{first}");
        assert_ne!(say(&client, &requests, other, "Hello").session, first);
        let client = rerun(&client, home, &restart);
        assert_eq!(say(&client, &requests, main, "Again").session, first);
    })
    .await;
}

#[tokio::test]
async fn cached_input_is_counted_apart_from_the_rest() {
    const CACHED: &str = r#"data: {"type":"response.output_text.delta","delta":"Hi"}

data: {"type":"response.completed","response":{"usage":{"input_tokens":4000,"input_tokens_details":{"cached_tokens":3900},"output_tokens":2}}}

"#;
    fixture(|home, requests| {
        let client = Client::discover(home).expect("connect");
        let main = client.profile().expect("profile").main_space_id;
        let sent = client.turn(main, &Turn::new("Hello")).expect("send");
        let request = requests.recv_timeout(WAIT).expect("model request");
        request.output.blocking_send(CACHED).expect("reply");
        let run = wait(&client, sent.run_id, |r| r.status == Status::Completed);
        let usage = run.chat.and_then(|c| c.usage).expect("usage");
        assert_eq!((usage.input_tokens, usage.cached_tokens), (4000, 3900));
        assert!(
            run.history
                .iter()
                .any(|h| h.contains("4000 input tokens (3900 cached)")),
            "{:?}",
            run.history
        );
    })
    .await;
}
