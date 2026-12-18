use super::*;

#[test]
fn spaces_recover_steering_and_activity_without_crossing_folder_or_task_boundaries() {
    use dux_protocol::{ActivityKind, Decision, Steer};

    let root = tempfile::tempdir().expect("project");
    let other = root.path().join("other");
    fs::create_dir(&other).expect("second directory");
    let home = root.path().join("profile");
    let (server, endpoint) = serve(&home);
    let first = client(&home);
    let second = client(&home);
    let space = first
        .open_space(root.path(), "default")
        .expect("default space");
    assert_eq!(
        second
            .open_space(&other.join(".."), "default")
            .expect("alias"),
        space
    );
    let qa = first
        .open_space(root.path(), "qa")
        .expect("independent named space");
    let other_space = first
        .open_space(&other, "default")
        .expect("separate directory");
    assert_ne!(space, other_space);
    assert!(first.open_space(root.path(), "a/b").is_err());
    let route = format!("spaces/{}/events", space.id);
    let response = agent()
        .get(format!("http://127.0.0.1:{}/v1/{route}", endpoint.port))
        .call()
        .expect("server must respond");
    assert_eq!(response.status(), 401);
    let mut feed = events(&endpoint, &route);
    let empty = feed.next().expect("initial snapshot");
    assert_eq!(empty.get("entries"), Some(&json!([])));
    assert_eq!(empty.get("names"), Some(&json!(["default", "qa"])));
    let request_id = Uuid::new_v4();
    let task = || Start {
        request_id,
        task: "Recover login".into(),
        workflow: "solo".into(),
    };
    let run = second.start_in(space.id, task()).expect("accept once");
    assert_eq!(
        first
            .start_in(space.id, task())
            .expect("reconnect retry")
            .id,
        run.id
    );
    assert!(first.start_in(qa.id, task()).is_err());
    let ready = feed
        .find(|s| {
            s.pointer("/entries/0/run/state").and_then(Value::as_str) == Some("awaiting_approval")
        })
        .expect("handoff should be ready");
    let old = serde_json::from_value(
        ready
            .pointer("/entries/0/run/approval")
            .expect("pending approval")
            .clone(),
    )
    .expect("approval token");
    let key = Uuid::new_v4();
    let follow_up = || Steer {
        request_id: key,
        text: "Check Safari".into(),
    };
    assert!(first.steer(qa.id, run.id, follow_up()).is_err());
    assert!(first.space(other_space.id, Some(run.id)).is_err());
    second
        .steer(space.id, run.id, follow_up())
        .expect("steer the existing run");
    drop(feed);
    drop(server);
    let (_restarted, endpoint) = serve(&home);
    let live = client(&home);
    assert_eq!(
        live.open_space(root.path(), "default").expect("re-open"),
        space
    );
    live.steer(space.id, run.id, follow_up())
        .expect("safe retry after lost reply");
    assert!(
        live.steer(
            space.id,
            run.id,
            Steer {
                request_id: key,
                text: "Other".into()
            }
        )
        .is_err()
    );
    let mut feed = events(&endpoint, &route);
    let new = feed
        .find(|s| {
            s.pointer("/entries/0/run/state").and_then(Value::as_str) == Some("awaiting_approval")
        })
        .expect("replacement draft");
    assert_ne!(
        new.pointer("/entries/0/run/approval")
            .expect("new approval"),
        &json!(old)
    );
    assert!(
        live.answer(
            run.id,
            Decision {
                approval: old,
                allow: true
            }
        )
        .is_err()
    );
    live.decide(run.id, true)
        .expect("approve corrected handoff");
    assert_eq!(
        live.export(run.id).expect("approved export"),
        "# Recover login\n\n- [ ] Check Safari"
    );
    assert!(
        live.steer(
            space.id,
            run.id,
            Steer {
                request_id: Uuid::new_v4(),
                text: "Too late".into()
            }
        )
        .is_err()
    );
    let page = live.space(space.id, None).expect("current conversation");
    assert_eq!(page.entries.len(), 1);
    let activity = &page.entries.first().expect("first task").activity;
    assert!(
        activity
            .windows(2)
            .all(|pair| matches!(pair,[a,b] if a.id<b.id && a.at<=b.at))
    );
    assert_eq!(
        activity.iter().map(|event| event.kind).collect::<Vec<_>>(),
        [
            ActivityKind::Started,
            ActivityKind::Drafted,
            ActivityKind::ApprovalRequested,
            ActivityKind::Steered,
            ActivityKind::Drafted,
            ActivityKind::ApprovalRequested,
            ActivityKind::Approved
        ]
    );
    assert!(live.space(qa.id, None).expect("qa").entries.is_empty());
    let unrelated = live.space(other_space.id, None).expect("other");
    assert_eq!(unrelated.names, ["default"]);
    assert!(unrelated.entries.is_empty());
}

#[test]
fn history_can_be_paged_and_an_older_task_can_be_followed_while_new_work_arrives() {
    use dux_protocol::SPACE_PAGE;
    let root = tempfile::tempdir().expect("project");
    let home = root.path().join("profile");
    let (_server, endpoint) = serve(&home);
    let client = client(&home);
    let space = client
        .open_space(root.path(), "development")
        .expect("named space")
        .id;
    let add = |task: &str| {
        client
            .start_in(
                space,
                Start {
                    request_id: Uuid::new_v4(),
                    task: task.into(),
                    workflow: "solo".into(),
                },
            )
            .expect("start task")
            .id
    };
    let first = add("First");
    let second = add("Second");
    for _ in 1..SPACE_PAGE {
        add("Other");
    }
    let page = client.space(space, None).expect("latest page");
    assert_eq!(page.entries.len(), SPACE_PAGE);
    assert_eq!(page.previous, Some(first));
    assert_eq!(page.next, None);
    let older = client.space(space, page.previous).expect("oldest");
    assert_eq!(older.entries.len(), 1);
    assert_eq!(older.next, Some(second));
    assert_eq!(older.previous, None);
    let focused = format!("spaces/{space}/events?focus={first}");
    let mut feed = events(&endpoint, &focused);
    assert_eq!(
        feed.next()
            .expect("specific task")
            .pointer("/entries/0/run/task"),
        Some(&json!("First"))
    );
    add("Newest");
    let newest = client.space(space, None).expect("latest page");
    assert_eq!(
        newest.entries.last().expect("most recent").run.task,
        "Newest"
    );
    assert_eq!(
        client
            .space(space, Some(first))
            .expect("anchored")
            .entries
            .last()
            .expect("earliest")
            .run
            .id,
        first
    );
}

#[test]
fn live_requires_authentication_and_negotiates_the_protocol_before_subscribing() {
    let root = tempfile::tempdir().expect("private directory");
    let home = root.path().join("profile");
    let (_server, endpoint) = serve(&home);
    let local = client(&home);
    let view: dux_protocol::live::View =
        serde_json::from_str(&cli(&home, &["live", "--space", "news"])).expect("CLI public view");
    assert_eq!(view, local.live(view.focus).expect("subscribe").into_view());
    assert!(view.history.is_empty());
    assert!(local.timeline(view.focus, 0).is_err());
    let request = |path: &str, token: Uuid, protocol: &str| {
        agent()
            .get(format!("http://127.0.0.1:{}/v1/{path}", endpoint.port))
            .header("Authorization", format!("Bearer {token}"))
            .header("Connection", "Upgrade")
            .header("Upgrade", "websocket")
            .header("Sec-WebSocket-Version", "13")
            .header("Sec-WebSocket-Key", "dGhlIHNhbXBsZSBub25jZQ==")
            .header("Sec-WebSocket-Protocol", protocol)
            .call()
            .expect("server must answer the handshake")
            .status()
    };
    let protocol = dux_protocol::live::PROTOCOL;
    for path in ["live?focus=1", "home?focus=1", "spaces/1/timeline?before=2"] {
        assert_eq!(request(path, Uuid::new_v4(), protocol), 401);
    }
    assert_eq!(request("live?focus=1", endpoint.token, "unknown"), 400);
    assert_eq!(
        request("live?focus=1&after=0", endpoint.token, protocol),
        400
    );
    assert_eq!(request("live?focus=999", endpoint.token, protocol), 404);
}
