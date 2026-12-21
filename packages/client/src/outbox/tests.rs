use super::*;
use dux_protocol::AccountState;

#[test]
fn encrypted_messages_survive_restart_and_only_open_in_their_own_profile() {
    let home = tempfile::tempdir().expect("private client profile");
    let mut profile = Profile {
        approvals: Default::default(),
        main_space_id: 1,
        server_id: Uuid::new_v4(),
        generation: Uuid::new_v4(),
        features: vec![],
        model: "test".into(),
        account: AccountState::Ready,
    };
    let first = Outbox::open(home.path(), &profile).expect("create outbox");
    let mut turn = Turn::new("Keep the address private");
    let id = turn.request_id;
    first.save(1, &turn).expect("store pending message");
    let path = first.path(id);
    let sealed = fs::read(&path).expect("ciphertext");
    assert!(!String::from_utf8_lossy(&sealed).contains(&turn.text));
    drop(first);
    let same = Outbox::open(home.path(), &profile).expect("reopen");
    assert_eq!(same.pending().expect("pending"), [id]);
    assert_eq!(same.read(id).expect("recover").turn, turn);
    same.save(1, &turn).expect("retry");
    assert!(same.save(2, &turn).is_err());
    turn.text.push('!');
    assert!(same.save(1, &turn).is_err());
    profile.generation = Uuid::new_v4();
    let other = Outbox::open(home.path(), &profile).expect("other profile");
    assert!(other.pending().expect("other messages").is_empty());
    fs::copy(&path, other.path(id)).expect("simulate file substitution");
    assert!(other.read(id).is_err());
    same.remove(id).expect("receipt");
    same.remove(id).expect("duplicate receipt");
    assert!(same.pending().expect("cleared").is_empty());
}

#[test]
fn lost_http_receipt_is_reconciled_after_client_restart() {
    use crate::Client;
    use dux_local::Endpoint;
    use dux_protocol::{Receipt, RunId};
    use std::{
        io::{BufRead, BufReader, Read},
        net::TcpListener,
        thread,
        time::Duration,
    };
    let home = tempfile::tempdir().expect("private client profile");
    let lock = dux_local::try_server_lock(home.path())
        .expect("open lease")
        .expect("own lease");
    let listener = TcpListener::bind("127.0.0.1:0").expect("loopback server");
    let endpoint = Endpoint {
        port: listener.local_addr().expect("address").port(),
        token: Uuid::new_v4(),
    };
    endpoint.publish(home.path()).expect("publish");
    let profile = Profile {
        approvals: Default::default(),
        main_space_id: 1,
        server_id: Uuid::new_v4(),
        generation: Uuid::new_v4(),
        features: vec!["turns".into()],
        model: "test".into(),
        account: AccountState::Ready,
    };
    let turn = Turn::new("Check the estimate");
    let receipt = Receipt {
        request_id: turn.request_id,
        run_id: RunId(1),
        attempt_id: Uuid::new_v4(),
        message_id: Uuid::new_v4(),
    };
    let expected = turn.clone();
    let thread = thread::spawn(move || {
        for delivery in 0..2 {
            for method in ["GET /v1/profile", "POST /v1/spaces/1/turns"] {
                let (mut stream, _) = listener.accept().expect("client request");
                stream
                    .set_read_timeout(Some(Duration::from_secs(3)))
                    .expect("timeout");
                let mut input = BufReader::new(&stream);
                let mut first = String::new();
                input.read_line(&mut first).expect("HTTP request line");
                assert!(first.starts_with(method), "{first}");
                let mut size = 0;
                for line in input.by_ref().lines() {
                    let line = line.expect("request header");
                    if line.is_empty() {
                        break;
                    }
                    if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length: ")
                    {
                        size = value.parse().expect("length");
                    }
                }
                let (status, response) = if method.starts_with("GET") {
                    ("200 OK", serde_json::to_string(&profile).expect("profile"))
                } else {
                    let mut data = vec![0; size];
                    input.read_exact(&mut data).expect("complete POST");
                    assert_eq!(
                        serde_json::from_slice::<Turn>(&data).expect("turn"),
                        expected
                    );
                    if delivery == 0 {
                        continue;
                    }
                    (
                        "202 Accepted",
                        serde_json::to_string(&receipt).expect("receipt"),
                    )
                };
                write!(stream,"HTTP/1.1 {status}\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{response}",response.len()).expect("send response");
            }
        }
        profile
    });
    let client = Client::discover(home.path()).expect("connect");
    assert!(client.turn(1, &turn).is_err());
    drop(client);
    let next = Client::discover(home.path()).expect("restart");
    assert_eq!(next.recover_turns().expect("replay pending"), 1);
    let profile = thread.join().expect("both deliveries");
    assert!(
        Outbox::open(home.path(), &profile)
            .expect("outbox")
            .pending()
            .expect("pending")
            .is_empty()
    );
    drop(lock);
}
