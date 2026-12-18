use super::*;

#[test]
fn chatgpt_login_is_private_and_only_the_current_callback_can_finish() {
    use dux_protocol::Account;

    let root = tempfile::tempdir().expect("test directory");
    let home = root.path().join("profile");
    let (server, endpoint) = serve(&home);
    let agent = agent();
    for route in ["status", "models"] {
        let response = agent
            .get(format!(
                "http://127.0.0.1:{}/v1/chatgpt/{route}",
                endpoint.port
            ))
            .call()
            .expect("server should respond");
        assert_eq!(response.status(), 401);
    }
    for route in ["login", "logout"] {
        let response = agent
            .post(format!(
                "http://127.0.0.1:{}/v1/chatgpt/{route}",
                endpoint.port
            ))
            .send_empty()
            .expect("server should respond");
        assert_eq!(response.status(), 401);
    }
    assert!(cli(&home, &["status"]).contains("Signed out"));
    let client = Client::discover(&home).expect("live client");
    assert!(client.models().is_err());
    let first = client.login().expect("begin browser login");
    let second = client.login().expect("replace previous attempt");
    assert!(client.login_result(first.id).is_err());
    assert!(client.cancel_login(first.id).is_err());
    assert_eq!(
        client
            .login_result(second.id)
            .expect("second login remains active"),
        None
    );
    let params = |url: &str| {
        let (_, query) = url.split_once('?').expect("OAuth parameters");
        form_urlencoded::parse(query.as_bytes())
            .into_owned()
            .collect::<std::collections::HashMap<_, _>>()
    };
    let args = params(&second.url);
    let get = |key| args.get(key).expect("required OAuth parameter");
    assert_eq!(get("client_id"), "dynamic_agent_client");
    assert_eq!(get("agent_name_hint"), "dux");
    assert_eq!(get("code_challenge_method"), "S256");
    assert!(get("scope").contains("chatgpt.tokens.use.direct"));
    let redirect = get("redirect_uri");
    assert!(redirect.starts_with("http://127.0.0.1:"));
    assert!(redirect.ends_with("/auth/callback"));
    let state = get("state");
    let stale = format!("{redirect}?state=earlier&error=access_denied");
    assert_eq!(
        agent
            .get(&stale)
            .call()
            .expect("wrong state should fail")
            .status(),
        400
    );
    assert!(
        client
            .submit_redirect(
                second.id,
                format!("https://example.com/?state={state}&code=fake")
            )
            .is_err()
    );
    assert_eq!(
        client
            .login_result(second.id)
            .expect("invalid callbacks must not consume login"),
        None
    );
    let denied = format!("{redirect}?state={state}&error=access_denied");
    assert_eq!(
        agent.get(&denied).call().expect("browser denial").status(),
        400
    );
    let error = client
        .login_result(second.id)
        .expect_err("denial must reach the waiting client");
    assert!(error.to_string().contains("declined"));
    assert_eq!(
        client.account().expect("current status"),
        Account::SignedOut
    );
    let third = client.login().expect("can retry login");
    assert!(cli(&home, &["logout"]).contains("Signed out"));
    assert!(client.login_result(third.id).is_err());
    drop(server);
    let (_server, _) = serve(&home);
    let client = Client::discover(&home).expect("server restarted");
    let next = client.login().expect("fresh login after restart");
    let fresh = params(&next.url);
    assert_eq!(
        fresh.get("ext_agent_host_id"),
        Some(get("ext_agent_host_id"))
    );
    for param in ["state", "nonce", "code_challenge"] {
        assert_ne!(fresh.get(param), Some(get(param)));
    }
    client.cancel_login(next.id).expect("cancel pending login");
    assert!(client.login_result(next.id).is_err());
}

#[test]
fn cli_login_accepts_cancellation_on_stdin() {
    use std::io::Write;
    use std::process::Stdio;

    let root = tempfile::tempdir().expect("test directory");
    let home = root.path().join("profile");
    let (_server, _) = serve(&home);
    let mut child = dux(&home)
        .args(["login", "--no-browser"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("CLI should prompt for sign-in");
    child
        .stdin
        .take()
        .expect("CLI input")
        .write_all(b"cancel\n")
        .expect("cancel command");
    let output = child.wait_with_output().expect("prompt should finish");
    assert!(
        String::from_utf8_lossy(&output.stdout)
            .contains("https://auth.openai.com/api/accounts/authorize?")
    );
    assert!(String::from_utf8_lossy(&output.stderr).contains("cancelled"));
    assert!(!output.status.success());
}
