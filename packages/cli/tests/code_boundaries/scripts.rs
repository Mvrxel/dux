use super::*;

#[test]
fn private_versions_are_immutable_and_project_scripts_are_explicit() {
    use dux_protocol::{Execute, Notify, Program, Save, Schedule};
    let fixture = Fixture::new();
    let server = fixture.serve();
    let dev = server.space(&fixture, "dev");
    let qa = server.space(&fixture, "qa");
    let code = server.client.code(dev);
    let source = "return input.value + 1";
    let first = server.eval(dev, Uuid::new_v4(), source, json!({"value":1}));
    assert_eq!(answer(&server.settled(first.id)), json!(2));
    let calls = code.calls(first.id).expect("inspect");
    let save = Save {
        name: "increment".into(),
        from: calls.first().expect("call").id,
    };
    assert!(server.client.code(qa).calls(first.id).is_err());
    assert!(server.client.code(qa).save(&save).is_err());
    assert_eq!(code.save(&save).expect("save"), "increment@1");
    assert_eq!(code.save(&save).expect("same call"), "increment@1");
    let second = server.eval(
        dev,
        Uuid::new_v4(),
        "return input.value+2",
        json!({"value":1}),
    );
    assert_eq!(answer(&server.settled(second.id)), json!(3));
    let v2 = code.calls(second.id).expect("inspect");
    assert_eq!(
        code.save(&Save {
            name: save.name,
            from: v2.first().expect("call").id
        })
        .expect("update"),
        "increment@2"
    );
    let request = |name: &str| {
        Execute::new(
            Program::Run {
                script: name.into(),
            },
            json!({"value":4}),
        )
    };
    assert!(
        server
            .client
            .code(qa)
            .execute(&request("increment@1"))
            .is_err()
    );
    assert_eq!(
        answer(
            &server.settled(
                code.execute(&request("increment@1"))
                    .expect("old version")
                    .id
            )
        ),
        json!(5)
    );
    assert_eq!(
        answer(
            &server.settled(
                code.execute(&request("increment@2"))
                    .expect("new version")
                    .id
            )
        ),
        json!(6)
    );
    let parent = server.eval(
        dev,
        Uuid::new_v4(),
        "return await scripts.run('increment@1', {value: 7})",
        json!({}),
    );
    assert_eq!(answer(&server.settled(parent.id)), json!(8));
    assert_eq!(
        code.publish("increment@1").expect("publish"),
        "project:increment"
    );
    assert!(code.publish("increment@2").is_err());
    assert_eq!(
        fs::read_to_string(fixture.project.join(".dux/scripts/increment.js")).expect("published"),
        source
    );
    assert_eq!(
        server.client.code(qa).scripts().expect("project scripts"),
        ["project:increment"]
    );
    let shared = server
        .client
        .code(qa)
        .execute(&request("project:increment"))
        .expect("shared");
    assert_eq!(answer(&server.settled(shared.id)), json!(5));
    let mut schedule = Schedule {
        request_id: Uuid::new_v4(),
        script: Some("increment@1".into()),
        workflow: None,
        cron: "0 9 * * 1-5".into(),
        timezone: "Europe/Warsaw".into(),
        notify: Notify::OnChange,
        input: json!({"value":3}),
    };
    let saved = code.schedule(&schedule).expect("schedule");
    assert_eq!(code.schedule(&schedule).expect("retry").id, saved.id);
    assert!(server.client.code(qa).remove(saved.id).is_err());
    schedule.script = Some("project:increment".into());
    schedule.request_id = Uuid::new_v4();
    assert!(code.schedule(&schedule).is_err());
    drop(server);
    let server = fixture.serve();
    let code = server.client.code(dev);
    assert_eq!(code.schedules().expect("survives restart").len(), 1);
    code.remove(saved.id).expect("disable");
    assert!(code.schedules().expect("list").is_empty());
}

#[test]
fn plugins_have_typed_inputs_outputs_and_read_only_capabilities() {
    let fixture = Fixture::new();
    fs::create_dir_all(fixture.home.join("plugins")).expect("create plugin dir");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&fixture.home, fs::Permissions::from_mode(0o700))
            .expect("private home");
    }
    fs::write(fixture.home.join("plugins/report.js"),r#"
export default definePlugin("report",{
  read: operation({input:t.object({path:t.string()}),output:t.array(t.string()),
    async run({path},{fs}){ return [(await fs.read(path)).text, typeof process,typeof fetch,typeof fs.patch] }}),
  invalid: operation({input:t.string(),output:t.boolean(),run(){return 42}})
})
"#).expect("install plugin");
    fs::write(
        fixture.home.join("plugins/ci.js"),
        include_str!("../../../codemode/sdk/ci.js"),
    )
    .expect("SDK example");
    fs::create_dir(fixture.project.join("reports")).expect("report directory");
    fs::write(
        fixture.project.join("reports/builds.json"),
        r#"[{"branch":"main","ok":true,"seconds":84}]"#,
    )
    .expect("build report");
    fs::write(fixture.project.join("report.txt"), "result").expect("report");
    let server = fixture.serve();
    let space = server.space(&fixture, "default");
    let run =
        |source: &str| server.settled(server.eval(space, Uuid::new_v4(), source, json!({})).id);
    assert_eq!(
        answer(&run("return await report.read({path: 'report.txt'})")),
        json!(["result", "undefined", "undefined", "undefined"])
    );
    assert_eq!(
        run("return await report.read({path:1})").status,
        Status::Failed
    );
    assert_eq!(
        run("return await report.invalid('x')").status,
        Status::Failed
    );
    assert_eq!(
        answer(&run("return await ci.durations({branch:'main'})")),
        json!([84])
    );
    assert_eq!(
        answer(&run("return api('report')")),
        json!(["report.invalid", "report.read"])
    );
    assert_eq!(
        answer(&run("return await fs.glob('**/*.txt')")),
        json!(["report.txt"])
    );
    assert_eq!(
        answer(&run("return await fs.search('result')")),
        json!([{"path":"report.txt","line":1,"text":"result"}])
    );
}

#[test]
fn script_state_limits_and_denied_effects_never_leak_to_another_worker() {
    let fixture = Fixture::new();
    let server = fixture.serve();
    let space = server.space(&fixture, "default");
    let run =
        |source: &str| server.settled(server.eval(space, Uuid::new_v4(), source, json!({})).id);
    assert_eq!(
        answer(&run("globalThis.secret = 1; return typeof fetch")),
        json!("undefined")
    );
    assert_eq!(answer(&run("return typeof secret")), json!("undefined"));
    assert_eq!(run("return 'x'.repeat(17000)").status, Status::Failed);
    assert_eq!(run("while(true) {}").status, Status::Failed);
    let pending = run(SHELL);
    let mut deny = decision(&pending);
    deny.allow = false;
    server.client.answer(pending.id, deny).expect("reject");
    assert_eq!(server.settled(pending.id).status, Status::Failed);
    assert!(!fixture.project.join("executions.txt").exists());
    assert_eq!(answer(&run("return 3")), json!(3));
}

#[cfg(unix)]
#[test]
fn external_agents_use_a_separate_read_only_process_after_approval() {
    use std::os::unix::fs::PermissionsExt;
    let fixture = Fixture::new();
    let adapters = fixture._root.path().join("adapters");
    fs::create_dir(&adapters).expect("isolated adapter directory");
    let adapter = adapters.join("codex");
    fs::write(&adapter, r#"#!/bin/sh
test -z "$DUX_HOME" && test -z "$_DUX_INTERNAL_SERVER" || exit 1
case "$*" in
  "exec --ephemeral --ignore-user-config --ignore-rules --sandbox read-only --skip-git-repo-check -- Inspect this") printf 'done' ;;
  *) exit 2 ;;
esac
"#).expect("stub agent executable");
    fs::set_permissions(adapter, fs::Permissions::from_mode(0o700)).expect("make executable");
    let server = fixture.serve();
    let space = server.space(&fixture, "dev");
    let source = "const worker=await agent.spawn({harness:'codex',task:'Inspect this'}); return await worker.result()";
    let run = server.eval(space, Uuid::new_v4(), source, json!({}));
    let pending = server.settled(run.id);
    assert_eq!(server.client.code(space).runs().expect("runs"), [run.id]);
    server
        .client
        .answer(run.id, decision(&pending))
        .expect("approve agent");
    assert_eq!(answer(&server.settled(run.id)), json!("done"));
    assert_eq!(server.client.code(space).runs().expect("runs").len(), 2);
}
