#![cfg(test)]
#![cfg(target_os = "linux")]

use dux_client::Client;
use dux_local::Endpoint;
use dux_protocol::{Control, Decision, Run, RunId, Status, Steer};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Child, Command},
    sync::Barrier,
    thread,
    time::{Duration, Instant},
};
use uuid::Uuid;

const TIMEOUT: Duration = Duration::from_secs(15);

struct Fixture {
    _root: tempfile::TempDir,
    home: PathBuf,
    project: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().expect("a private test directory is required");
        let home = root.path().join("profile");
        let project = root.path().join("project");
        fs::create_dir(&project).expect("the project must exist outside DUX_HOME");
        Self {
            _root: root,
            home,
            project,
        }
    }

    fn serve(&self) -> Server {
        let endpoint_file = self.home.join("server.json");
        let previous = fs::read(&endpoint_file).ok();
        let mut command = Command::new(env!("CARGO_BIN_EXE_dux"));
        let adapters = self._root.path().join("adapters");
        if adapters.exists() {
            command.env("PATH", adapters);
        }
        let mut process = Process(
            command
                .current_dir(&self.project)
                .env("DUX_HOME", &self.home)
                .env("_DUX_INTERNAL_SERVER", "1")
                .spawn()
                .expect("a private dux server must launch"),
        );
        let deadline = Instant::now() + TIMEOUT;
        loop {
            if let Ok(bytes) = fs::read(&endpoint_file)
                && previous.as_ref() != Some(&bytes)
            {
                let endpoint = serde_json::from_slice(&bytes).expect("a valid server endpoint");
                let client = Client::discover(&self.home).expect("the server must be discoverable");
                client.health().expect("the private server must be ready");
                return Server {
                    _process: process,
                    endpoint,
                    client,
                };
            }
            assert!(
                process
                    .0
                    .try_wait()
                    .expect("inspect server startup")
                    .is_none(),
                "the server exited before publishing its endpoint"
            );
            assert!(Instant::now() < deadline, "server startup timed out");
            thread::sleep(Duration::from_millis(25));
        }
    }
}

struct Process(Child);

impl Drop for Process {
    fn drop(&mut self) {
        if self
            .0
            .try_wait()
            .expect("inspect the private server")
            .is_none()
        {
            self.0.kill().expect("the private server must stop");
        }
        self.0.wait().expect("the private server must be reaped");
    }
}

struct Server {
    _process: Process,
    endpoint: Endpoint,
    client: Client,
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .proxy(None)
        .http_status_as_error(false)
        .timeout_global(Some(TIMEOUT))
        .build()
        .into()
}

impl Server {
    fn space(&self, fixture: &Fixture, name: &str) -> i64 {
        self.client
            .open_space(&fixture.project, name)
            .expect("the private project space must open")
            .id
    }

    fn url(&self, space: i64) -> String {
        format!(
            "http://127.0.0.1:{}/v1/spaces/{space}/code",
            self.endpoint.port
        )
    }

    fn eval(&self, space: i64, request_id: Uuid, source: &str, input: Value) -> Run {
        let mut response = agent()
            .post(self.url(space))
            .header("Authorization", format!("Bearer {}", self.endpoint.token))
            .send_json(json!({
                "op": "eval",
                "request_id": request_id,
                "source": source,
                "input": input,
            }))
            .expect("the code endpoint must respond");
        assert!(response.status().is_success(), "{}", response.status());
        let run: Run = response
            .body_mut()
            .read_json()
            .expect("code must return a protocol run");
        assert!(run.chat.is_some(), "code runs must expose their attempt");
        run
    }

    fn settled(&self, id: RunId) -> Run {
        let deadline = Instant::now() + TIMEOUT;
        loop {
            let run = self
                .client
                .show(id)
                .expect("the code run must remain readable");
            if run.status != Status::Generating {
                return run;
            }
            assert!(
                Instant::now() < deadline,
                "code run {id} did not settle: {run:?}"
            );
            thread::sleep(Duration::from_millis(25));
        }
    }
}

fn decision(run: &Run) -> Decision {
    assert!(
        matches!(run.status, Status::AwaitingApproval { .. }),
        "{run:?}"
    );
    let approval = match run.status {
        Status::AwaitingApproval { approval } => Some(approval),
        _ => None,
    }
    .expect("an effect must have a pending approval token");
    Decision {
        approval,
        allow: true,
    }
}

fn attempt(run: &Run) -> Uuid {
    run.chat
        .as_ref()
        .expect("code must expose a chat attempt")
        .attempt_id
}

fn answer(run: &Run) -> Value {
    assert_eq!(run.status, Status::Completed, "{run:?}");
    serde_json::from_str(
        run.chat
            .as_ref()
            .expect("completed code must have a chat")
            .answer(),
    )
    .expect("completed code must return a JSON result")
}

const SHELL: &str = "await shell.exec('printf x >> executions.txt'); return {done: true};";

#[test]
fn code_requires_authentication_and_reads_only_the_project() {
    let fixture = Fixture::new();
    fs::write(fixture.project.join("document.txt"), "project text").expect("seed a project file");
    let server = fixture.serve();
    let space = server.space(&fixture, "code");
    let response = agent()
        .post(server.url(space))
        .send_json(json!({
            "op": "eval", "request_id": Uuid::new_v4(),
            "source": "return await fs.read('document.txt');", "input": {},
        }))
        .expect("unauthenticated requests must receive a response");
    assert_eq!(response.status(), 401);
    assert!(
        server
            .client
            .space(space, None)
            .expect("read the empty space")
            .entries
            .is_empty()
    );

    let run = server.eval(
        space,
        Uuid::new_v4(),
        "return await fs.read(input.path);",
        json!({"path": "document.txt"}),
    );
    let result = answer(&server.settled(run.id));
    assert_eq!(result.get("text"), Some(&json!("project text")));
    let path = result
        .get("path")
        .and_then(Value::as_str)
        .expect("read must return its path");
    assert!(Path::new(path).ends_with("document.txt"));
    assert!(
        !result
            .get("hash")
            .and_then(Value::as_str)
            .expect("read must return a content hash")
            .is_empty()
    );
}

#[test]
fn request_retries_and_competing_approvals_execute_shell_only_once() {
    let fixture = Fixture::new();
    let server = fixture.serve();
    let space = server.space(&fixture, "code");
    let request_id = Uuid::new_v4();
    let run = server.eval(space, request_id, SHELL, json!({}));
    let pending = server.settled(run.id);
    let approval = decision(&pending).approval;
    let retry = server.eval(space, request_id, SHELL, json!({}));
    assert_eq!(retry.id, run.id);
    assert_eq!(attempt(&retry), attempt(&pending));
    assert_eq!(decision(&retry).approval, approval);
    assert!(!fixture.project.join("executions.txt").exists());

    let barrier = Barrier::new(2);
    let outcomes = thread::scope(|scope| {
        let approve = || {
            let client = Client::discover(&fixture.home).expect("each approver must connect");
            barrier.wait();
            client.answer(
                run.id,
                Decision {
                    approval,
                    allow: true,
                },
            )
        };
        let first = scope.spawn(approve);
        let second = approve();
        [
            first.join().expect("the competing approver must finish"),
            second,
        ]
    });
    assert_eq!(outcomes.iter().filter(|result| result.is_ok()).count(), 1);
    assert_eq!(answer(&server.settled(run.id)), json!({"done": true}));
    assert_eq!(
        fs::read_to_string(fixture.project.join("executions.txt"))
            .expect("the approved shell command must execute"),
        "x"
    );

    assert_eq!(server.eval(space, request_id, SHELL, json!({})).id, run.id);
    assert_eq!(answer(&server.settled(run.id)), json!({"done": true}));
    assert_eq!(
        fs::read_to_string(fixture.project.join("executions.txt"))
            .expect("read the execution count after retry"),
        "x"
    );
    assert_eq!(
        server
            .client
            .space(space, None)
            .expect("read the run history")
            .entries
            .len(),
        1
    );
}

#[test]
fn patch_requires_approval_and_rechecks_the_hash_before_writing() {
    let fixture = Fixture::new();
    let path = fixture.project.join("document.txt");
    fs::write(&path, "original").expect("seed the patch target");
    let server = fixture.serve();
    let space = server.space(&fixture, "code");
    let source = "const file = await fs.read('document.txt'); await fs.patch(file.path, input.text, {expectedHash: file.hash}); return {text: (await fs.read(file.path)).text};";
    let run = server.eval(space, Uuid::new_v4(), source, json!({"text": "approved"}));
    let pending = server.settled(run.id);
    assert_eq!(
        fs::read_to_string(&path).expect("read before approval"),
        "original"
    );
    server
        .client
        .answer(run.id, decision(&pending))
        .expect("approve the patch");
    assert_eq!(answer(&server.settled(run.id)), json!({"text": "approved"}));
    assert_eq!(
        fs::read_to_string(&path).expect("read the approved patch"),
        "approved"
    );

    let run = server.eval(
        space,
        Uuid::new_v4(),
        source,
        json!({"text": "must not overwrite"}),
    );
    let pending = server.settled(run.id);
    let approval = decision(&pending);
    fs::write(&path, "concurrent edit").expect("simulate a change while approval is pending");
    server
        .client
        .answer(run.id, approval)
        .expect("accept the decision before checking the effect");
    let failed = server.settled(run.id);
    assert_eq!(failed.status, Status::Failed, "{failed:?}");
    assert_eq!(
        fs::read_to_string(&path).expect("read after the stale patch"),
        "concurrent edit"
    );
}

#[test]
fn cancellation_invalidates_approval_and_retries_cannot_revive_the_effect() {
    let fixture = Fixture::new();
    let server = fixture.serve();
    let space = server.space(&fixture, "code");
    let request_id = Uuid::new_v4();
    let run = server.eval(space, request_id, SHELL, json!({}));
    let pending = server.settled(run.id);
    let approval = decision(&pending);
    let control = Control::new(attempt(&pending));
    let cancelled = server
        .client
        .chat(space)
        .cancel(run.id, &control)
        .expect("cancel the pending code attempt");
    assert_eq!(cancelled.status, Status::Cancelled);
    assert!(server.client.answer(run.id, approval).is_err());
    let retry = server.eval(space, request_id, SHELL, json!({}));
    assert_eq!(retry.id, run.id);
    assert_eq!(server.settled(run.id).status, Status::Cancelled);
    assert!(!fixture.project.join("executions.txt").exists());
}

#[test]
fn restart_interrupts_pending_approval_without_replaying_the_effect() {
    let fixture = Fixture::new();
    let server = fixture.serve();
    let space = server.space(&fixture, "code");
    let request_id = Uuid::new_v4();
    let run = server.eval(space, request_id, SHELL, json!({}));
    let pending = server.settled(run.id);
    let approval = decision(&pending);
    drop(server);

    let server = fixture.serve();
    let interrupted = server.settled(run.id);
    assert_eq!(interrupted.status, Status::Interrupted, "{interrupted:?}");
    assert!(server.client.answer(run.id, approval).is_err());
    let retry = server.eval(space, request_id, SHELL, json!({}));
    assert_eq!(retry.id, run.id);
    assert_eq!(server.settled(run.id).status, Status::Interrupted);
    assert!(!fixture.project.join("executions.txt").exists());
}

#[test]
fn controls_require_the_owning_space_and_current_attempt() {
    let fixture = Fixture::new();
    let server = fixture.serve();
    let owner = server.space(&fixture, "owner");
    let other = server.space(&fixture, "other");
    let run = server.eval(owner, Uuid::new_v4(), SHELL, json!({}));
    let pending = server.settled(run.id);
    let control = Control::new(attempt(&pending));
    assert!(server.client.chat(other).cancel(run.id, &control).is_err());
    assert!(server.client.chat(other).resume(run.id, &control).is_err());
    assert!(
        server
            .client
            .chat(other)
            .steer(run.id, &Steer::new("replace the code"))
            .is_err()
    );
    assert!(
        server
            .client
            .chat(owner)
            .cancel(run.id, &Control::new(Uuid::new_v4()))
            .is_err()
    );
    assert_eq!(
        server
            .client
            .show(run.id)
            .expect("read after rejected controls"),
        pending
    );
    assert!(
        server
            .client
            .space(other, None)
            .expect("read the unrelated space")
            .entries
            .is_empty()
    );
    assert!(!fixture.project.join("executions.txt").exists());

    let cancelled = server
        .client
        .chat(owner)
        .cancel(run.id, &control)
        .expect("the owning space can cancel its attempt");
    assert_eq!(cancelled.status, Status::Cancelled);
    assert!(
        server
            .client
            .chat(other)
            .resume(run.id, &Control::new(attempt(&cancelled)))
            .is_err()
    );
    assert_eq!(
        server
            .client
            .show(run.id)
            .expect("cross-space resume must preserve cancellation")
            .status,
        Status::Cancelled
    );
}

#[cfg(unix)]
#[test]
fn symlinks_cannot_read_or_patch_outside_the_project() {
    let fixture = Fixture::new();
    let outside = tempfile::tempdir().expect("a directory outside the project is required");
    let secret = outside.path().join("secret.txt");
    fs::write(&secret, "outside content").expect("seed the outside file");
    std::os::unix::fs::symlink(outside.path(), fixture.project.join("escape"))
        .expect("create a directory symlink escape");
    std::os::unix::fs::symlink(&secret, fixture.project.join("linked.txt"))
        .expect("create a file symlink escape");
    let server = fixture.serve();
    let space = server.space(&fixture, "code");
    fs::write(fixture.project.join("document.txt"), "outside content")
        .expect("seed an identical allowed file to obtain its hash");
    let read = server.eval(
        space,
        Uuid::new_v4(),
        "return await fs.read('document.txt');",
        json!({}),
    );
    let result = answer(&server.settled(read.id));
    let hash = result
        .get("hash")
        .expect("the allowed read must return a hash");
    for path in ["escape/secret.txt", "linked.txt", "../profile/server.json"] {
        let read = server.eval(
            space,
            Uuid::new_v4(),
            "return await fs.read(input.path);",
            json!({"path": path}),
        );
        let failed = server.settled(read.id);
        assert_eq!(failed.status, Status::Failed, "{path}: {failed:?}");
        assert!(
            !failed
                .chat
                .as_ref()
                .expect("failed code must retain its attempt")
                .answer()
                .contains("outside content")
        );
    }
    for path in ["escape/secret.txt", "linked.txt"] {
        let patch = server.eval(
            space,
            Uuid::new_v4(),
            "return await fs.patch(input.path, 'escaped', {expectedHash: input.hash});",
            json!({"path": path, "hash": hash}),
        );
        let mut failed = server.settled(patch.id);
        if matches!(failed.status, Status::AwaitingApproval { .. }) {
            server
                .client
                .answer(patch.id, decision(&failed))
                .expect("approval cannot grant access outside the project");
            failed = server.settled(patch.id);
        }
        assert_eq!(failed.status, Status::Failed, "{path}: {failed:?}");
        assert_eq!(
            fs::read_to_string(&secret).expect("read the protected outside file"),
            "outside content"
        );
    }
}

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
        script: "increment@1".into(),
        cron: "0 9 * * 1-5".into(),
        timezone: "Europe/Warsaw".into(),
        notify: Notify::OnChange,
        input: json!({"value":3}),
    };
    let saved = code.schedule(&schedule).expect("schedule");
    assert_eq!(code.schedule(&schedule).expect("retry").id, saved.id);
    assert!(server.client.code(qa).remove(saved.id).is_err());
    schedule.script = "project:increment".into();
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
        include_str!("../../codemode/sdk/ci.js"),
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
