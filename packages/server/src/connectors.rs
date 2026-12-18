use crate::{Engine, Fault, Host, Result};
use aws_lc_rs::hmac;
use axum::{
    Router,
    body::Bytes,
    extract::{DefaultBodyLimit, Path, State},
    http::{HeaderMap, StatusCode},
    routing::post,
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::Deserialize;
use std::{collections::BTreeMap, io, net::Ipv4Addr, sync::Arc, time::Duration};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Settings {
    port: u16,
    connectors: BTreeMap<String, Connector>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Connector {
    space: i64,
    secret: String,
    destination: Option<String>,
}
fn key(secret: &str) -> hmac::Key {
    hmac::Key::new(hmac::HMAC_SHA256, secret.as_bytes())
}
fn signed(id: &str, timestamp: &str, body: &[u8]) -> Vec<u8> {
    let mut bytes = format!("{id}.{timestamp}.").into_bytes();
    bytes.extend_from_slice(body);
    bytes
}

impl Settings {
    pub(super) fn load(home: &std::path::Path, engine: &Engine) -> io::Result<Option<Self>> {
        let data = match std::fs::read(home.join("connectors.json")) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        let settings: Self = serde_json::from_slice(&data)?;
        let mut keys = std::collections::BTreeSet::new();
        if settings.connectors.len() > 16 || settings.port == 0 {
            return Err(io::Error::other("Invalid local connector configuration"));
        }
        for (name, connector) in &settings.connectors {
            if !crate::project::valid_name(name)
                || connector.secret.len() < 32
                || !keys.insert(&connector.secret)
            {
                return Err(io::Error::other(
                    "Each connector needs a unique secret of at least 32 bytes",
                ));
            }
            if let Some(target) = &connector.destination {
                let url = reqwest::Url::parse(target).map_err(io::Error::other)?;
                if !(url.scheme() == "https"
                    || url.scheme() == "http" && url.host_str() == Some("127.0.0.1"))
                    || !url.username().is_empty()
                    || url.password().is_some()
                {
                    return Err(io::Error::other(
                        "Expected an HTTPS or local test destination",
                    ));
                }
            }
            engine
                .register_connector(name, connector.space, connector.destination.is_some())
                .map_err(|e| io::Error::other(format!("{e:?}")))?;
        }
        Ok(Some(settings))
    }

    pub(super) async fn serve(
        self,
        host: Host,
    ) -> io::Result<tokio::task::JoinHandle<io::Result<()>>> {
        let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, self.port)).await?;
        let client = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(5))
            .build()
            .map_err(io::Error::other)?;
        let settings = Arc::new(self);
        let mut stop = host.shutdown.subscribe();
        let routes = Router::new()
            .route("/webhooks/{connector}", post(receive))
            .layer(DefaultBodyLimit::max(8192))
            .with_state((host.clone(), settings.clone()));
        Ok(tokio::spawn(async move {
            let send = tokio::spawn(settings.send(host, client));
            let result = axum::serve(listener, routes)
                .with_graceful_shutdown(async move {
                    if stop.wait_for(|done| *done).await.is_err() {
                        eprintln!("Connector stopped")
                    }
                })
                .await;
            send.abort();
            result
        }))
    }

    async fn send(self: Arc<Self>, host: Host, client: reqwest::Client) {
        let mut updates = host.changed.subscribe();
        let mut interval = tokio::time::interval(Duration::from_secs(1));
        loop {
            tokio::select! {_=updates.changed()=>{},_=interval.tick()=>{}}
            let result = async {
                let Some(notice) = host.engine.call(|e| e.notification()).await? else {
                    return Ok(());
                };
                let connector = self
                    .connectors
                    .get(&notice.connector)
                    .ok_or(Fault::Missing)?;
                let dest = connector.destination.as_ref().ok_or(Fault::Missing)?;
                let now = jiff::Timestamp::now().as_second().to_string();
                let sig = hmac::sign(
                    &key(&connector.secret),
                    &signed(&notice.id, &now, notice.body.as_bytes()),
                );
                let success = client
                    .post(dest)
                    .header("content-type", "application/json")
                    .header("webhook-id", &notice.id)
                    .header("webhook-timestamp", now)
                    .header(
                        "webhook-signature",
                        format!("v1,{}", STANDARD.encode(sig.as_ref())),
                    )
                    .body(notice.body.clone())
                    .send()
                    .await
                    .is_ok_and(|r| r.status().is_success());
                let axum::Json(()) = host.change(move |e| e.delivered(notice, success)).await?;
                Ok::<_, Fault>(())
            }
            .await;
            if let Err(e) = result {
                eprintln!("Cannot deliver notification: {e:?}")
            }
        }
    }
}

async fn receive(
    State((host, settings)): State<(Host, Arc<Settings>)>,
    Path(name): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<StatusCode> {
    let connector = settings.connectors.get(&name).ok_or(Fault::Missing)?;
    let header = |name: &str| {
        headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .ok_or(Fault::Missing)
    };
    let id = header("webhook-id")?.to_owned();
    let ts = header("webhook-timestamp")?;
    let timestamp = ts.parse::<i64>().map_err(|_e| Fault::Missing)?;
    if id.is_empty()
        || id.len() > 128
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
        || jiff::Timestamp::now().as_second().abs_diff(timestamp) > 300
    {
        return Ok(StatusCode::UNAUTHORIZED);
    }
    let sig = STANDARD
        .decode(
            header("webhook-signature")?
                .strip_prefix("v1,")
                .ok_or(Fault::Missing)?,
        )
        .map_err(|_e| Fault::Missing)?;
    if hmac::verify(&key(&connector.secret), &signed(&id, ts, &body), &sig).is_err() {
        return Ok(StatusCode::UNAUTHORIZED);
    }
    let report =
        serde_json::from_slice(&body).map_err(|_e| Fault::Invalid("Invalid check event"))?;
    let space = connector.space;
    let axum::Json(()) = host
        .change(move |e| e.report(&name, space, &id, report))
        .await?;
    Ok(StatusCode::NO_CONTENT)
}
