use super::*;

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
