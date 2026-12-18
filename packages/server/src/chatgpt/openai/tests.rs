use super::super::Accounts;
use super::*;
use aws_lc_rs::{
    rsa,
    signature::{self, KeyPair},
};
use axum::{
    Json, Router,
    http::{HeaderMap, StatusCode},
    routing::{get, post},
};
use dux_protocol::{Account, Login};
use serde_json::{Value, json};
use std::{collections::HashMap, fs, sync::Arc};
use tokio::net::TcpListener;

fn sign(key: &rsa::KeyPair, nonce: &str) -> String {
    let now = jsonwebtoken::get_current_timestamp();
    let claims = json!({
        "iss": ISSUER, "sub": "account", "aud": "issued", "exp": now + 3600,
        "email": "user@example.com", "nonce": nonce,
    });
    let head = BASE64.encode(br#"{"alg":"RS256","kid":"test"}"#);
    let data = format!("{head}.{}", BASE64.encode(claims.to_string()));
    let mut signature = vec![0; key.public_modulus_len()];
    key.sign(
        &signature::RSA_PKCS1_SHA256,
        &rand::SystemRandom::new(),
        data.as_bytes(),
        &mut signature,
    )
    .expect("test identity must be signed");
    format!("{data}.{}", BASE64.encode(signature))
}

fn fields(form: &str) -> HashMap<String, String> {
    form_urlencoded::parse(form.as_bytes())
        .into_owned()
        .collect()
}

async fn serve(routes: Router) -> String {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("loopback port");
    let address = listener.local_addr().expect("assigned address");
    tokio::spawn(async move {
        axum::serve(listener, routes)
            .await
            .expect("test HTTP server");
    });
    format!("http://{address}")
}

async fn provider() -> (OpenAi, Arc<rsa::KeyPair>) {
    let key =
        Arc::new(rsa::KeyPair::generate(rsa::KeySize::Rsa2048).expect("temporary signing key"));
    let public = key.public_key();
    let jwks = json!({"keys":[{
        "kid":"test", "alg":"RS256", "kty":"RSA", "use":"sig",
        "e":BASE64.encode(public.exponent().big_endian_without_leading_zero()),
        "n":BASE64.encode(public.modulus().big_endian_without_leading_zero()),
    }]});
    let signer = key.clone();
    let routes = Router::new()
        .route("/.well-known/jwks.json", get(move || async move { Json(jwks) }))
        .route("/api/accounts/oauth/token", post(move |body: String| async move {
            let form = fields(&body);
            assert_eq!(form.get("client_id").expect("issued client id"), "issued");
            assert_eq!(form.get("resource").expect("resource"), RESOURCE);
            if form.get("grant_type").expect("grant type") == "refresh_token" {
                assert_eq!(form.get("refresh_token").expect("refresh credential"), "first-refresh");
                return Json(json!({"access_token":"rotated", "refresh_token":"next-refresh", "expires_in":3600}));
            }
            let verifier = form.get("code_verifier").expect("PKCE verifier");
            let challenge = BASE64.encode(digest::digest(&digest::SHA256, verifier.as_bytes()));
            let (nonce, expected) = form.get("code").expect("authorization code").split_once('.').expect("test verifier binding");
            assert_eq!(challenge, expected);
            Json(json!({
                "access_token":"first-access", "refresh_token":"first-refresh", "expires_in":1,
                "id_token":sign(&signer, nonce), "scope":format!("openid {PLAN}"),
            }))
        }))
        .route("/models", get(|headers: HeaderMap| async move {
            assert_eq!(headers.get("authorization").expect("model authorization"), "Bearer rotated");
            Json(json!({"models":[
                {"slug":"one","display_name":"First","visibility":"list"},
                {"slug":"private","display_name":"Hidden","visibility":"hide"},
                {"slug":"two","display_name":"Second","visibility":"list"}
            ]}))
        }))
        .route("/api/accounts/oauth/revoke", post(|body: String| async move {
            let form = fields(&body);
            assert_eq!(form.get("token").expect("rotated refresh token"), "next-refresh");
            assert_eq!(form.get("client_id").expect("issued client id"), "issued");
            StatusCode::OK
        }));
    (local_provider(serve(routes).await), key)
}

fn local_provider(origin: String) -> OpenAi {
    let mut service = OpenAi::new();
    service.auth.clone_from(&origin);
    service.api = origin;
    service.http = Agent::config_builder()
        .proxy(None)
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(3)))
        .build()
        .into();
    service
}

#[tokio::test]
async fn verifies_signatures_nonce_and_issued_audience() {
    let (service, key) = provider().await;
    tokio::task::spawn_blocking(move || {
        let token = sign(&key, "nonce");
        service
            .identity(&token, "issued", "nonce")
            .expect("verified identity");
        assert!(service.identity(&token, "another", "nonce").is_err());
        assert!(service.identity(&token, "issued", "stale").is_err());
        let forged = format!(
            "{}.{:0<342}",
            token.rsplit_once('.').expect("JWT signature").0,
            ""
        );
        assert!(service.identity(&forged, "issued", "nonce").is_err());
    })
    .await
    .expect("identity checks must run");
}

#[tokio::test]
async fn manual_login_persists_rotating_credentials_and_lists_only_visible_models() {
    let (service, _) = provider().await;
    let home = tempfile::tempdir().expect("temporary home");
    let (routes, _worker, _service) = super::super::routes::build(home.path(), Box::new(service));
    let api = format!("{}/v1/chatgpt", serve(routes).await);
    tokio::task::spawn_blocking(move || {
        let agent: Agent = Agent::config_builder()
            .proxy(None)
            .timeout_global(Some(Duration::from_secs(5)))
            .build()
            .into();
        let login = || -> Login {
            agent
                .post(format!("{api}/login"))
                .send_empty()
                .expect("begin login")
                .body_mut()
                .read_json()
                .expect("login response")
        };
        let begin = login();
        let params = fields(begin.url.split_once('?').expect("login query").1);
        let param = |name| params.get(name).expect("OAuth parameter");
        let redirect = format!(
            "{}?code={}.{}&client_id=issued&state={}",
            param("redirect_uri"),
            param("nonce"),
            param("code_challenge"),
            param("state")
        );
        let finish = || {
            agent
                .post(format!("{api}/login/{}", begin.id))
                .send_json(json!({"url":redirect}))
        };
        finish().expect("valid redirect connects ChatGPT");
        assert!(matches!(finish(), Err(ureq::Error::StatusCode(409))));
        let path = home.path().join("chatgpt.json");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&path)
                    .expect("saved profile")
                    .permissions()
                    .mode()
                    & 0o777,
                0o600
            );
        }
        let status = || {
            agent
                .get(format!("{api}/status"))
                .call()
                .expect("status")
                .body_mut()
                .read_json::<Value>()
                .expect("redacted status")
        };
        let expected = json!({"state":"connected","email":"user@example.com","plan_enabled":true});
        assert_eq!(status(), expected);
        let saved = fs::read_to_string(&path).expect("refreshed credentials");
        assert!(saved.contains("next-refresh"));
        assert!(!saved.contains("first-refresh"));
        let models = agent
            .get(format!("{api}/models"))
            .call()
            .expect("authorized catalog")
            .body_mut()
            .read_json::<Vec<Model>>()
            .expect("model list");
        assert_eq!(
            models.iter().map(|m| m.slug.as_str()).collect::<Vec<_>>(),
            ["one", "two"]
        );
        let result = agent
            .post(format!("{api}/logout"))
            .send_empty()
            .expect("sign out")
            .body_mut()
            .read_json::<Value>()
            .expect("revocation status");
        assert_eq!(result, json!({"revocation_confirmed":true}));
        assert_eq!(status(), json!(Account::SignedOut));
        let cleared = fs::read_to_string(&path).expect("registration is retained");
        assert!(!cleared.contains("rotated") && !cleared.contains("next-refresh"));
        let reauth = login();
        let query = fields(reauth.url.split_once('?').expect("reauth query").1);
        assert_eq!(query.get("client_id").expect("reused client ID"), "issued");
        assert_eq!(
            query.get("ext_agent_host_id"),
            Some(param("ext_agent_host_id"))
        );
        assert!(!query.contains_key("agent_name_hint"));
        let callback = |query: &HashMap<String, String>| {
            let param = |name| query.get(name).expect("returning sign-in parameter");
            format!(
                "{}?code={}.{}&state={}",
                param("redirect_uri"),
                param("nonce"),
                param("code_challenge"),
                param("state")
            )
        };
        let wrong_client = format!("{}&client_id=someone-else", callback(&query));
        assert!(matches!(
            agent.get(wrong_client).call(),
            Err(ureq::Error::StatusCode(400))
        ));
        assert_eq!(status(), json!(Account::SignedOut));
        let retry = login();
        let query = fields(retry.url.split_once('?').expect("retry query").1);
        agent
            .get(callback(&query))
            .call()
            .expect("browser can reauthorize without repeating the client id");
        let account = agent
            .get(format!("{api}/login/{}", retry.id))
            .call()
            .expect("login result")
            .body_mut()
            .read_json::<Value>()
            .expect("redacted login response");
        assert_eq!(account, expected);
    })
    .await
    .expect("account lifecycle must succeed");
}

#[test]
fn identity_alone_does_not_grant_plan_access() {
    let tokens = Tokens {
        access_token: "access".into(),
        refresh_token: "refresh".into(),
        expires_in: 3600,
        id_token: None,
        scope: Some("openid profile chatgpt.tokens.use.direct.extra".into()),
    };
    assert!(
        !tokens
            .session(true)
            .expect("valid identity session")
            .plan_enabled
    );
}

fn accounts(home: &std::path::Path, origin: &str) -> Accounts {
    Accounts {
        file: home.join("chatgpt.json"),
        provider: Box::new(local_provider(origin.to_owned())),
        pending: None,
        finished: None,
    }
}

#[tokio::test]
async fn failed_code_exchange_reuses_the_unverified_client_after_restart() {
    let origin = serve(Router::new().route(
        "/api/accounts/oauth/token",
        post(|| async {
            (
                StatusCode::BAD_REQUEST,
                Json(json!({"error":"invalid_grant"})),
            )
        }),
    ))
    .await;
    tokio::task::spawn_blocking(move || {
        let home = tempfile::tempdir().expect("private profile");
        let start = |service: &mut Accounts| {
            let login = service
                .login(
                    "http://127.0.0.1:1234/auth/callback".into(),
                    tokio::sync::oneshot::channel().0,
                )
                .expect("start authorization");
            (
                login.id,
                fields(login.url.split_once('?').expect("authorization query").1),
            )
        };
        let mut service = accounts(home.path(), &origin);
        let (id, first) = start(&mut service);
        let callback = format!(
            "{}?code=expired&client_id=issued&state={}",
            first.get("redirect_uri").expect("redirect"),
            first.get("state").expect("state")
        );
        assert!(service.complete(id, &callback).is_err());
        drop(service);

        let mut restarted = accounts(home.path(), &origin);
        assert_eq!(
            restarted.status().expect("unverified client"),
            Account::SignedOut
        );
        let (_, retry) = start(&mut restarted);
        assert_eq!(retry.get("client_id").expect("issued client"), "issued");
        assert_eq!(
            retry.get("ext_agent_host_id"),
            first.get("ext_agent_host_id")
        );
        assert!(!retry.contains_key("agent_name_hint"));
    })
    .await
    .expect("failed login recovery");
}

#[tokio::test]
async fn rejected_catalog_access_refreshes_once_and_only_revocation_clears_the_session() {
    let origin = serve(Router::new()
        .route("/models", get(|headers: HeaderMap| async move {
            if headers.get("authorization").expect("model authorization") == "Bearer rotated" {
                (StatusCode::OK, Json(json!({"models":[{"slug":"one","display_name":"First","visibility":"list"}]})))
            } else {
                (StatusCode::UNAUTHORIZED, Json(json!({})))
            }
        }))
        .route("/api/accounts/oauth/token", post(|body: String| async move {
            let form = fields(&body);
            match form.get("refresh_token").expect("refresh token").as_str() {
                "valid" => (StatusCode::OK, Json(json!({"access_token":"rotated", "refresh_token":"next", "expires_in":3600}))),
                "revoked" => (StatusCode::BAD_REQUEST, Json(json!({"error":"invalid_grant"}))),
                "still-rejected" => (StatusCode::OK, Json(json!({"access_token":"rejected", "refresh_token":"valid", "expires_in":3600}))),
                _ => (StatusCode::BAD_REQUEST, Json(json!({"error":"temporarily_unavailable"}))),
            }
        }))
    ).await;
    tokio::task::spawn_blocking(move || {
        let home = tempfile::tempdir().expect("private profile");
        let service = accounts(home.path(), &origin);
        let save = |refresh: &str| {
            let mut profile = service.read().expect("profile");
            profile.registration = Some(Registration {
                client: "issued".into(),
                subject: "account".into(),
                email: None,
                session: Some(Session {
                    access: "access".into(),
                    refresh: refresh.into(),
                    expires: SystemTime::now() + Duration::from_secs(3600),
                    plan_enabled: true,
                }),
            });
            service.save(&profile).expect("save unexpired session");
        };
        let saved_refresh = || {
            service
                .read()
                .expect("saved session")
                .session()
                .map(|session| session.refresh.clone())
        };

        save("valid");
        let models = service.models().expect("retry with fresh credentials");
        assert_eq!(models.first().expect("visible model").slug, "one");
        assert_eq!(saved_refresh().as_deref(), Some("next"));

        save("still-rejected");
        assert!(
            service.models().is_err(),
            "a second rejection must stop the retry"
        );
        assert_eq!(saved_refresh().as_deref(), Some("valid"));

        save("transient");
        assert!(service.models().is_err());
        assert_eq!(saved_refresh().as_deref(), Some("transient"));

        save("revoked");
        assert!(service.models().is_err());
        assert_eq!(saved_refresh(), None);
        let restarted = accounts(home.path(), &origin);
        assert_eq!(
            restarted.status().expect("status after revocation"),
            Account::SignedOut
        );
    })
    .await
    .expect("catalog session handling");
}
