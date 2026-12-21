//! Editing files and running commands through the public protocol.
use super::*;

impl Server {
    /// Runs a script and allows each operation it asks for. Returns what was shown each time.
    fn approve_all(&self, space: i64, source: &str, input: Value) -> (Run, Vec<String>) {
        let id = self.eval(space, Uuid::new_v4(), source, input).id;
        let mut shown = Vec::new();
        loop {
            let run = self.settled(id);
            if !matches!(run.status, Status::AwaitingApproval { .. }) {
                return (run, shown);
            }
            self.client
                .answer(id, decision(&run))
                .expect("the pending operation must accept a decision");
            shown.push(run.draft);
        }
    }
}

fn failure(run: &Run) -> String {
    assert_eq!(run.status, Status::Failed, "{run:?}");
    run.chat
        .as_ref()
        .expect("failed code must retain its attempt")
        .answer()
        .to_owned()
}

#[test]
fn an_agent_can_create_edit_and_check_a_file() {
    let fixture = Fixture::new();
    let server = fixture.serve();
    let space = server.space(&fixture, "code");
    let (run, shown) = server.approve_all(
        space,
        "await fs.write('src/deep/app.sh', 'name=world\\necho \"hello $name\"\\n');
         await fs.edit('./src/deep/app.sh', [{oldText: 'world', newText: 'dux'}]);
         const run = await shell.exec('bash app.sh; exit 3', {cwd: 'src/deep'});
         return {run, files: await fs.list('src/deep')};",
        json!({}),
    );
    let result = answer(&run);
    assert_eq!(
        result.get("run"),
        Some(&json!({
            "stdout": "hello dux\n", "stderr": "", "code": 3, "signal": null,
            "timedOut": false, "truncated": false,
        }))
    );
    assert_eq!(
        result.get("files"),
        Some(&json!([{"name": "app.sh", "type": "file"}]))
    );
    let [write, edit, shell] = shown.as_slice() else {
        assert_eq!(
            shown.len(),
            3,
            "each effect needs its own approval: {shown:?}"
        );
        return;
    };
    assert_eq!(
        write,
        "fs.write\nsrc/deep/app.sh\nNew file\n+ name=world\n+ echo \"hello $name\"\n"
    );
    assert_eq!(
        edit,
        "fs.edit\nsrc/deep/app.sh\n@@ line 1\n- name=world\n+ name=dux\n"
    );
    assert!(shell.contains("$ bash app.sh; exit 3"), "{shell}");
    assert!(shell.contains("src/deep"), "{shell}");
}

#[test]
fn a_mistaken_change_fails_without_asking_and_a_stale_one_is_not_written() {
    let fixture = Fixture::new();
    let path = fixture.project.join("notes.txt");
    fs::write(&path, "one\none\n").expect("seed the file");
    let server = fixture.serve();
    let space = server.space(&fixture, "code");
    for (source, reason) in [
        (
            "await fs.edit('notes.txt', [{oldText: 'two', newText: 'x'}])",
            "not found",
        ),
        (
            "await fs.edit('notes.txt', [{oldText: 'one', newText: 'x'}])",
            "2 places",
        ),
        ("await fs.write('notes.txt', 'x')", "already exists"),
        ("await fs.write('../outside.txt', 'x')", "Unavailable"),
        ("await fs.write('.git/config', 'x')", "Unavailable"),
        (
            "await fs.write('notes.txt', 'x', {expectedHash: 'stale'})",
            "changed",
        ),
    ] {
        let (run, shown) = server.approve_all(space, source, json!({}));
        let error = failure(&run);
        assert!(error.contains(reason), "{source}: {error}");
        assert!(shown.is_empty(), "{source} must not ask: {shown:?}");
    }

    let source = "await fs.edit('notes.txt', [{oldText: 'one\\none', newText: 'two'}])";
    let run = server.eval(space, Uuid::new_v4(), source, json!({}));
    let approval = decision(&server.settled(run.id));
    fs::write(&path, "zero\none\none\n").expect("change the file while approval is pending");
    server
        .client
        .answer(run.id, approval)
        .expect("accept the decision before checking the effect");
    assert!(failure(&server.settled(run.id)).contains("changed"));
    assert_eq!(
        fs::read_to_string(&path).expect("read the concurrent edit"),
        "zero\none\none\n"
    );
}

#[cfg(unix)]
#[test]
fn new_files_cannot_follow_links_out_of_the_project() {
    let fixture = Fixture::new();
    let outside = tempfile::tempdir().expect("a directory outside the project is required");
    std::os::unix::fs::symlink(outside.path(), fixture.project.join("escape"))
        .expect("create a directory symlink escape");
    let server = fixture.serve();
    let space = server.space(&fixture, "code");
    for source in [
        "await fs.write('escape/new.txt', 'x')",
        "await fs.write('escape/deep/new.txt', 'x')",
        "await fs.list('escape')",
        "await fs.glob('**/*', {path: 'escape'})",
        "await shell.exec('touch new.txt', {cwd: 'escape'})",
    ] {
        let (run, _) = server.approve_all(space, source, json!({}));
        failure(&run);
    }
    assert_eq!(
        fs::read_dir(outside.path())
            .expect("list the outside directory")
            .count(),
        0
    );
}

#[test]
fn long_files_are_read_in_pages_that_cannot_be_written_back() {
    let fixture = Fixture::new();
    let text: String = (1..=20_000).map(|n| format!("line {n}\n")).collect();
    fs::write(fixture.project.join("long.txt"), &text).expect("seed a long file");
    fs::create_dir(fixture.project.join(".github")).expect("create a hidden directory");
    fs::write(fixture.project.join(".github/ci.yml"), "runs-on: linux\n").expect("seed CI");
    let server = fixture.serve();
    let space = server.space(&fixture, "code");
    let run =
        |source: &str| server.settled(server.eval(space, Uuid::new_v4(), source, json!({})).id);
    assert_eq!(
        answer(&run("let count = 0, offset = 1, pages = 0;
             while (offset) {
               const page = await fs.read('long.txt', {offset});
               if (page.hash) throw new Error('a page must not have a hash');
               count += page.text.length; offset = page.nextOffset; pages++;
             }
             return {count, several: pages > 1};")),
        json!({"count": text.len(), "several": true})
    );
    assert_eq!(
        answer(&run(
            "return (await fs.read('long.txt', {offset: 7, limit: 2})).text"
        )),
        json!("line 7\nline 8\n")
    );
    assert_eq!(
        answer(&run(
            "return [await fs.search('^LINE 1999\\\\d$'.toLowerCase(), {regex: true}).then(r => r.length),
                     (await fs.search('line 1.')).length,
                     (await fs.search('runs-on: <linux>|linux', {regex: true, path: '.github'})).length]"
        )),
        json!([10, 0, 1])
    );
}

#[test]
fn commands_return_bounded_output_and_leave_nothing_running() {
    let fixture = Fixture::new();
    let server = fixture.serve();
    let space = server.space(&fixture, "code");
    let shell = |command: &str, options: Value| {
        let (run, _) = server.approve_all(
            space,
            "return await shell.exec(input.command, input.options)",
            json!({"command": command, "options": options}),
        );
        answer(&run)
    };
    // Quotes and line breaks take twice the space in the JSON result, on both streams.
    let long = shell(
        "echo first; for ((i = 0; i < 30000; i++)); do echo '\"'; echo '\"' >&2; done; echo last",
        json!({}),
    );
    let stdout = long.get("stdout").and_then(Value::as_str).expect("stdout");
    assert!(stdout.starts_with("first\n") && stdout.ends_with("last\n"));
    assert_eq!(long.get("truncated"), Some(&json!(true)));
    assert_eq!(long.get("code"), Some(&json!(0)));

    let started = Instant::now();
    let stopped = shell(
        "echo begun; (sleep 2; echo late > late.txt) & sleep 30",
        json!({"timeout": 1}),
    );
    assert_eq!(stopped.get("timedOut"), Some(&json!(true)));
    assert_eq!(stopped.get("code"), Some(&Value::Null));
    assert_eq!(stopped.get("stdout"), Some(&json!("begun\n")));

    let left = shell("(sleep 2; echo late > late.txt) & echo done", json!({}));
    assert_eq!(left.get("stdout"), Some(&json!("done\n")));
    assert_eq!(left.get("timedOut"), Some(&json!(false)));
    assert!(started.elapsed() < Duration::from_secs(10));
    thread::sleep(Duration::from_millis(2500));
    assert!(!fixture.project.join("late.txt").exists());
}

#[test]
fn commands_find_user_tools_without_seeing_server_settings() {
    let fixture = Fixture::new();
    let server = fixture.serve();
    let space = server.space(&fixture, "code");
    let (run, _) = server.approve_all(space, "return (await shell.exec('env')).stdout", json!({}));
    let environment = answer(&run);
    let environment = environment.as_str().expect("the environment is text");
    let names: Vec<_> = environment
        .lines()
        .filter_map(|line| line.split('=').next())
        .collect();
    assert!(names.contains(&"PATH"), "{names:?}");
    assert!(
        !names
            .iter()
            .any(|name| name.contains("DUX") || name.contains("CARGO")),
        "{names:?}"
    );
}
