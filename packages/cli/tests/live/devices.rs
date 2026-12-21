use super::*;
use dux_protocol::device::{Access, Enrollment, Invitation};
use ureq::tls::{Certificate, ClientCert, PrivateKey, TlsConfig};

fn register(home: &Path, access: Access) -> (ureq::Agent, Invitation) {
    let identity =
        rcgen::generate_simple_self_signed(vec!["device".into()]).expect("test identity");
    let input = Enrollment {
        name: "Laptop".into(),
        certificate: identity.cert.der().to_vec(),
        access,
    };
    let grant = client(home)
        .invite(&input)
        .expect("owner can invite a device");
    assert!(grant.device.pending);
    assert!(client(home).invite(&input).is_err());
    let credential = ClientCert::new_with_certs(
        &[Certificate::from_der(&input.certificate).to_owned()],
        PrivateKey::from_pem(identity.signing_key.serialize_pem().as_bytes()).expect("PKCS8"),
    );
    let root = Certificate::from_der(&grant.address.server.certificate).to_owned();
    let tls = TlsConfig::builder()
        .client_cert(Some(credential))
        .root_certs([root].into())
        .build();
    let http = ureq::Agent::config_builder()
        .proxy(None)
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(3)))
        .tls_config(tls)
        .build()
        .into();
    (http, grant)
}

fn url(port: u16, path: &str) -> String {
    format!("https://127.0.0.1:{port}/v1/{path}")
}

#[test]
fn paired_devices_are_scoped_revocable_and_pinned_across_restarts() {
    let root = tempfile::tempdir().expect("private temporary root");
    let home = root.path().join("profile");
    let (mut server, endpoint) = serve(&home);
    let owner = client(&home);
    let (reader, grant) = register(&home, Access::Read);
    let port = grant.address.port;
    let read = |agent: &ureq::Agent, port| agent.get(url(port, "profile")).call();
    let (worker, _) = register(&home, Access::Work);
    let (approver, _) = register(&home, Access::Approve);
    assert_eq!(read(&reader, port).expect("read profile").status(), 200);
    assert!(
        owner
            .devices()
            .expect("devices")
            .iter()
            .any(|d| d.id == grant.device.id && !d.pending)
    );
    for agent in [&reader, &worker, &approver] {
        let response = agent
            .post(url(port, "stop"))
            .header("Authorization", format!("Bearer {}", endpoint.token))
            .send_empty()
            .expect("stop is local only");
        assert_eq!(response.status(), 403);
        assert!(
            agent
                .get(url(port, "devices"))
                .call()
                .expect("no admin")
                .status()
                .is_client_error()
        );
        assert_eq!(
            agent
                .post(url(port, "chatgpt/logout"))
                .send_empty()
                .expect("no logout")
                .status(),
            403
        );
    }
    let space = |agent: &ureq::Agent| {
        agent
            .post(url(port, "spaces"))
            .send_json(json!({"request_id":Uuid::new_v4(),"name":"Travel"}))
            .expect("personal space")
            .status()
    };
    assert_eq!(space(&reader), 403);
    assert_eq!(space(&worker), 200);
    let decide = |agent: &ureq::Agent| {
        agent
            .post(url(port, "runs/1/decision"))
            .send_json(json!({"approval":Uuid::new_v4(),"allow":true}))
            .expect("decision")
            .status()
    };
    assert_eq!(decide(&worker), 403);
    assert_eq!(decide(&approver), 404);
    // Without approvals a message can run commands, so work access is not enough to send one.
    let turn = |agent: &ureq::Agent| {
        agent
            .post(url(port, "spaces/1/turns"))
            .send_json(json!({"request_id":Uuid::new_v4(),"text":"Hello"}))
            .expect("turn")
            .status()
    };
    let ask = |agent: &ureq::Agent| {
        agent
            .put(url(port, "profile/approvals"))
            .send_json(json!({"approvals":"ask"}))
            .expect("mode")
            .status()
    };
    let folder = |agent: &ureq::Agent| {
        agent
            .put(url(port, "spaces/1/folder"))
            .send_json(json!({"directory":root.path()}))
            .expect("folder")
            .status()
    };
    let browse = |agent: &ureq::Agent| {
        agent
            .get(url(port, "folders?path=/"))
            .call()
            .expect("browse")
            .status()
    };
    let suggest = |agent: &ureq::Agent| {
        agent
            .get(url(port, "repositories"))
            .call()
            .expect("suggestions")
            .status()
    };
    let project = |agent: &ureq::Agent| {
        agent
            .post(url(port, "projects"))
            .send_json(json!({"request_id":Uuid::new_v4(),"directory":root.path(),"name":null}))
            .expect("project")
            .status()
    };
    let control = |agent: &ureq::Agent, action: &str| {
        agent
            .post(url(port, &format!("spaces/1/tasks/9/{action}")))
            .send_json(json!({"request_id":Uuid::new_v4(),"expected_revision":1,"text":null}))
            .expect("task control")
            .status()
    };
    assert_eq!(turn(&worker), 403);
    // The approver gets past access and stops at the missing ChatGPT account.
    assert_eq!(turn(&approver), 409);
    assert_eq!(control(&worker, "resume"), 403);
    assert_eq!(control(&worker, "cancel"), 404);
    assert_eq!(control(&reader, "cancel"), 403);
    for agent in [&reader, &worker] {
        assert_eq!(ask(agent), 403);
        assert_eq!(folder(agent), 403);
        assert_eq!(browse(agent), 403);
        assert_eq!(project(agent), 403);
    }
    assert_eq!(suggest(&worker), 403);
    assert_eq!(browse(&approver), 200);
    assert_eq!(suggest(&approver), 200);
    assert_eq!(project(&approver), 200);
    assert_eq!(folder(&approver), 200);
    assert_eq!(ask(&approver), 200);
    assert_eq!(turn(&worker), 409);
    assert_eq!(turn(&reader), 403);
    owner.stop(&home).expect("stop private server");
    server.expect_success();
    let (_again, _) = serve(&home);
    let address = client(&home).address().expect("new address");
    assert_eq!(address.server, grant.address.server);
    assert_eq!(
        read(&reader, address.port).expect("same device").status(),
        200
    );
    let other = root.path().join("other");
    let (_other, _) = serve(&other);
    let (_, other_device) = register(&other, Access::Read);
    assert!(read(&reader, other_device.address.port).is_err());
    cli(&home, &["devices", "revoke", &grant.device.id.to_string()]);
    assert!(read(&reader, address.port).is_err());
    assert_eq!(
        read(&worker, address.port)
            .expect("other device stays connected")
            .status(),
        200
    );
    assert!(!cli(&home, &["devices", "list"]).contains(&grant.device.id.to_string()));
}

#[test]
fn unclaimed_invitations_expire_and_do_not_create_sessions() {
    let root = tempfile::tempdir().expect("private temporary root");
    let home = root.path().join("profile");
    let (_server, _) = serve(&home);
    let (reader, grant) = register(&home, Access::Read);
    rusqlite::Connection::open(home.join("dux.db"))
        .expect("test db")
        .execute("UPDATE devices SET expires=unixepoch()-1", [])
        .expect("expire grant");
    assert!(
        reader
            .get(url(grant.address.port, "profile"))
            .call()
            .is_err()
    );
    assert!(client(&home).devices().expect("registry").is_empty());
}
