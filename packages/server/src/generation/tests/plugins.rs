use super::*;

fn restart_with_settings(home: &Path, client: &Client, restart: &channel::Sender<()>) -> Client {
    client.stop(home).expect("stop for restart");
    restart.blocking_send(()).expect("restart");
    let start = Instant::now();
    while !home.join("server.json").exists() {
        assert!(start.elapsed() < WAIT, "restart timed out");
        thread::sleep(Duration::from_millis(10));
    }
    Client::discover(home).expect("discover new server")
}

#[tokio::test]
async fn plugin_grants_gate_rank_and_deferral_without_changing_normal_delivery() {
    restarting_fixture(|home, requests, restart| {
        let first = Client::discover(home).expect("server");
        let s = first.open_space(home, "default").expect("space").id;
        let plugins = home.join("plugins");
        fs::create_dir(&plugins).expect("profile plugins");
        fs::write(
            plugins.join("later.js"),
            include_str!("../../../../codemode/sdk/later.js"),
        )
        .expect("later");
        fs::write(
            plugins.join("project-auth.js"),
            include_str!("../../../../codemode/sdk/project-auth.js"),
        )
        .expect("ranker");
        let before = restart_with_settings(home, &first, &restart);
        assert_eq!(
            before.tasks(s).capabilities().expect("caps").get("hooks"),
            Some(&json!({}))
        );
        fs::write(
            home.join("grants.json"),
            r#"{"later":["message.delivery"],"projectAuth":["context.rank","agent.settled"]}"#,
        )
        .expect("grant");
        let client = restart_with_settings(home, &before, &restart);
        let caps = client.tasks(s).capabilities().expect("caps");
        assert_eq!(
            caps.pointer("/hooks/context.rank"),
            Some(&json!(["projectAuth"]))
        );
        let running = client
            .chat(s)
            .send(&Prompt::new("test", "Check login"))
            .expect("running");
        let call = requests.recv_timeout(WAIT).expect("provider");
        let mut next = Prompt::new("test", "Follow up");
        next.delivery = Some(dux_protocol::Delivery {
            plugin: "later".into(),
            mode: "later".into(),
            expected_attempt_id: attempt(&running),
            target_run_id: running.id,
        });
        let deferred = client.chat(s).send(&next).expect("defer");
        assert_eq!(deferred.status, Status::Queued);
        assert!(requests.try_recv().is_err());
        call.output.blocking_send(DONE).expect("first done");
        let follow = requests
            .recv_timeout(WAIT)
            .expect("deferred message released");
        assert!(follow.body.to_string().contains("Follow up"));
        follow.output.blocking_send(DONE).expect("done");
        wait(&client, deferred.id, |r| r.status == Status::Completed);
        assert_eq!(client.chat(s).send(&next).expect("receipt").id, deferred.id);
        assert!(requests.try_recv().is_err());
    })
    .await;
}

#[tokio::test]
async fn a_signed_check_resumes_once_and_retries_only_the_outgoing_notification() {
    use aws_lc_rs::hmac;
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    const WATCH: &str = r#"data: {"type":"response.completed","response":{"output":[{"type":"custom_tool_call","name":"code","namespace":"dux","status":"completed","call_id":"watch","input":"await tasks.create({goal:'Wait for CI'}); await checks.watch({connector:'ci',repository:'app',revision:'head',build:'42'}); return tasks.wait()"}]}}

"#;
    const FINISH: &str = r#"data: {"type":"response.completed","response":{"output":[{"type":"custom_tool_call","name":"code","namespace":"dux","status":"completed","call_id":"finish","input":"return tasks.complete({summary:'Internal only'})"}]}}

"#;
    const KEY: &str = "local-fixture-unique-connector-secret";
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("receiver");
    let address = listener.local_addr().expect("address");
    let (send, deliveries) = mpsc::sync_channel(4);
    let count = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let router = Router::new().route(
        "/notify",
        post(move |headers: HeaderMap, body: String| {
            let n = count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            send.try_send((headers, body)).expect("notification");
            async move {
                if n == 0 {
                    axum::http::StatusCode::SERVICE_UNAVAILABLE
                } else {
                    axum::http::StatusCode::NO_CONTENT
                }
            }
        }),
    );
    let receiver =
        tokio::spawn(async move { axum::serve(listener, router).await.expect("local sink") });
    restarting_fixture(move|home,requests,restart|{
        let first=Client::discover(home).expect("server");
        let space=first.open_space(home,"default").expect("space").id;
        let port=std::net::TcpListener::bind("127.0.0.1:0").expect("local port").local_addr().expect("address").port();
        let config=json!({"port":port,"connectors":{"ci":{"space":space,"secret":KEY,"destination":format!("http://{address}/notify")}}});
        fs::write(home.join("connectors.json"),config.to_string()).expect("configure");
        let client=restart_with_settings(home,&first,&restart);
        let run=client.chat(space).send(&Prompt::new("test","Monitor CI")).expect("start");
        requests.recv_timeout(WAIT).expect("coordinator").output.blocking_send(WATCH).expect("watch");
        wait(&client,run.id,|r|matches!(r.status,Status::AwaitingApproval{..}));
        client.decide(run.id,true).expect("allow bounded wake");
        wait(&client,run.id,|r|r.status==Status::Completed);
        let task=client.tasks(space).list().expect("tasks").pop().expect("task");
        assert_eq!(task.state,dux_protocol::TaskState::Waiting);
        let key=hmac::Key::new(hmac::HMAC_SHA256,KEY.as_bytes());
        let client=restart_with_settings(home,&client,&restart);
        let post=|id:&str,revision:&str,offset:i64,valid:bool|{
            let ts=jiff::Timestamp::now().as_second()+offset;
            let body=json!({"repository":"app","revision":revision,"build":"42","status":"passed"}).to_string();
            let signature=hmac::sign(&key,format!("{id}.{ts}.{body}").as_bytes());
            let sig=if valid{STANDARD.encode(signature.as_ref())}else{STANDARD.encode([0;32])};
            ureq::Agent::config_builder().proxy(None).http_status_as_error(false).build().new_agent()
                .post(format!("http://127.0.0.1:{port}/webhooks/ci")).header("webhook-id",id)
                .header("webhook-timestamp",ts.to_string()).header("webhook-signature",format!("v1,{sig}"))
                .send(&body).expect("deliver").status().as_u16()
        };
        assert_eq!(post("one","head",0,false),401);
        assert_eq!(post("one","head",-400,true),401);
        assert_eq!(post("old","old",0,true),204);
        assert!(requests.try_recv().is_err());
        assert_eq!(post("one","head",0,true),204);
        assert_eq!(post("one","head",0,true),204);
        let wake=requests.recv_timeout(WAIT).expect("wake");
        assert!(wake.body.to_string().contains("check.finished"));
        wake.output.blocking_send(FINISH).expect("finish");
        let mut ids=Vec::new();
        for _ in 0..2{
            let (headers,body)=deliveries.recv_timeout(WAIT).expect("outbound retry");
            assert!(!body.contains("Internal only"));
            let header=|name:&str|headers.get(name).expect("header").to_str().expect("header value");
            let id=header("webhook-id");
            ids.push(id.to_owned());
            let ts=header("webhook-timestamp");
            let signature=STANDARD.decode(header("webhook-signature").strip_prefix("v1,").expect("version")).expect("signature");
            hmac::verify(&key,format!("{id}.{ts}.{body}").as_bytes(),&signature).expect("valid signature");
        }
        assert_eq!(ids.first(),ids.last());
        let client=restart_with_settings(home,&client,&restart);
        assert_eq!(post("one","head",0,true),204);
        let history=client.tasks(space).history(task.id,0).expect("history");
        assert_eq!(history.events.iter().filter(|e|e.kind=="check.finished").count(),1);
        assert_eq!(client.tasks(space).get(task.id).expect("final").state,dux_protocol::TaskState::Completed);
        assert!(requests.try_recv().is_err());
    }).await;
    receiver.abort();
}

#[tokio::test]
async fn subscriptions_can_only_run_the_explicitly_granted_script_and_do_not_replay() {
    use dux_protocol::{Execute, Program, Save};
    restarting_fixture(|home,requests,restart|{
        let client=Client::discover(home).expect("connect");
        let s=client.open_space(home,"hooks").expect("space").id;
        let code=client.code(s);
        let eval=|source:&str|code.execute(&Execute::new(Program::Eval{source:source.into()},json!({}))).expect("execute");
        for (name,src) in [("route","return {action:'run', script:'report@1'}"),("report","return input.event?.type ?? null")]{
            let run=eval(src);
            wait(&client,run.id,|r|r.status==Status::Completed);
            let from=code.calls(run.id).expect("call").first().expect("saved call").id;
            code.save(&Save{name:name.into(),from}).expect("pin script");
        }
        let register=eval("await tasks.create({goal:'Deploy'}); await hooks.on({event:'task.completed',script:'route@1'}); await hooks.on({event:'task.completed',script:'route@1',allowScript:'report@1'});return tasks.complete({summary:'Ready'})");
        for _ in 0..2{
            wait(&client,register.id,|r|matches!(r.status,Status::AwaitingApproval{..}));
            client.decide(register.id,true).expect("approve subscription");
        }
        wait(&client,register.id,|r|r.status==Status::Completed);
        let id=client.tasks(s).list().expect("tasks").first().expect("promoted").id;
        let start=Instant::now();
        let follow=loop{
            let events=client.tasks(s).history(id,0).expect("history").events;
            if events.iter().any(|e|e.kind=="hook.failed") && let Some(run)=events.iter().find(|e|e.kind=="hook.started").and_then(|e|e.run_id){break run}
            assert!(start.elapsed()<WAIT,"missing hook events {events:?}");
            thread::sleep(Duration::from_millis(10));
        };
        let report=wait(&client,follow,|r|r.status==Status::Completed);
        assert_eq!(report.chat.expect("report").answer(),r#""task.completed""#);
        let client=restart_with_settings(home,&client,&restart);
        let events=client.tasks(s).history(id,0).expect("history after restart").events;
        assert_eq!(events.iter().filter(|e|e.kind=="hook.started").count(),1);
        assert!(requests.try_recv().is_err());
    }).await;
}
