use super::*;

#[test]
fn new_profiles_use_astra_unless_overridden() {
    for (model, expected) in [(None, "gpt-6.3-astra"), (Some("custom"), "custom")] {
        let root = tempfile::tempdir().expect("private temporary root");
        let home = root.path().join("profile");
        let mut command = dux(&home);
        command.env_remove("DUX_MODEL");
        if let Some(model) = model {
            command.env("DUX_MODEL", model);
        }
        let (_server, _) = common::server::launch(
            &home,
            command,
            Duration::from_secs(5),
            Duration::from_millis(20),
        );
        assert_eq!(
            client(&home).profile().expect("new profile").model,
            expected
        );
    }
}

#[test]
fn personal_commands_share_the_profile_and_keep_projects_explicit() {
    let root = tempfile::tempdir().expect("private temporary root");
    let home = root.path().join("profile");
    let (_server, endpoint) = serve(&home);
    let read = |args: &[&str]| serde_json::from_str::<Value>(&cli(&home, args)).expect("CLI JSON");
    let profile = client(&home).profile().expect("profile");
    let inbox = read(&["inbox"]);
    assert_eq!(inbox.get("focus"), Some(&json!(profile.main_space_id)));
    let name = "Weekend plans";
    assert_ne!(
        inbox.get("focus"),
        read(&["inbox", "--space", name]).get("focus")
    );
    assert_eq!(read(&["approvals"]), json!([]));
    let denied = dux(&home)
        .args(["ask", "Write a summary"])
        .output()
        .expect("signed out");
    assert!(!denied.status.success());
    assert!(String::from_utf8_lossy(&denied.stderr).contains("Sign in"));
    assert_eq!(read(&["inbox"]).get("history"), Some(&json!([])));
    let project = root.path().join("notes");
    fs::create_dir(&project).expect("project");
    let folder = project.canonicalize().expect("canonical folder");
    let path = folder.to_str().expect("path");
    assert_eq!(cli(&home, &["folder"]).trim(), "No folder");
    assert_eq!(cli(&home, &["folder", path]).trim(), path);
    assert_eq!(cli(&home, &["folder", "--space", name]).trim(), "No folder");
    assert_eq!(cli(&home, &["folder", "--clear"]).trim(), "No folder");
    assert_eq!(cli(&home, &["mode"]).trim(), "auto");
    assert_eq!(cli(&home, &["mode", "full"]).trim(), "full");
    assert_eq!(cli(&home, &["mode", "ask"]).trim(), "ask");
    let links = read(&["projects", "--attach", project.to_str().expect("path")]);
    let project_id = links.pointer("/0/id").expect("linked project").to_string();
    assert_eq!(read(&["projects", "--space", name]), json!([]));
    assert_eq!(read(&["projects", "--detach", &project_id]), json!([]));
    let url = format!(
        "http://127.0.0.1:{}/v1/spaces/{}/turns",
        endpoint.port, profile.main_space_id
    );
    let post = |text: &str| {
        agent()
            .post(&url)
            .header("Authorization", format!("Bearer {}", endpoint.token))
            .header("Content-Type", "application/json")
            .send(serde_json::to_vec(&dux_protocol::Turn::new(text)).expect("request"))
            .expect("HTTP response")
    };
    assert_eq!(post(&"a".repeat(16385)).status(), 413);
    assert_eq!(post("").status(), 400);
    let mut setup = post("Check this");
    assert_eq!(setup.status(), 409);
    assert_eq!(
        setup
            .body_mut()
            .read_json::<Value>()
            .expect("error")
            .get("code"),
        Some(&json!("setup_required"))
    );
}
