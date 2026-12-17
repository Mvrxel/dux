mod openai;
mod responses;

use crate::{Fault, Result, Worker};
use axum::{
    Json, Router,
    extract::{Path, RawQuery, State},
    http::{StatusCode, header},
    routing::{get, post},
};
use dux_protocol::{Account, Login, LoginRedirect, Logout, Model};
use serde::{Deserialize, Serialize};
use std::{
    fs, io,
    net::Ipv4Addr,
    path::PathBuf,
    sync::{Arc, Weak, mpsc},
    time::{Duration, Instant, SystemTime},
};
use tokio::{net::TcpListener, sync::oneshot, task::JoinHandle};
use uuid::Uuid;

const LIFETIME: Duration = Duration::from_secs(300);
const EXPIRED: &str = "Sign-in expired or cancelled. Start again.";
const NOT_CONNECTED: &str = "Sign in with ChatGPT first.";

type Service = Arc<Worker<Accounts>>;

trait Provider: Send {
    fn authorize(&self, profile: &Profile, redirect: String) -> Result<(String, Authorization)>;
    fn exchange(&self, auth: &Authorization, client: &str, code: &str) -> Result<Registration>;
    fn refresh(&self, client: &str, session: &Session) -> Result<Option<Session>>;
    fn models(&self, access: &str) -> Result<ModelResponse>;
    fn revoke(&self, client: &str, refresh: &str) -> bool;
}

enum ModelResponse {
    Unauthorized,
    Available(Vec<Model>),
}

#[derive(Serialize, Deserialize)]
struct Profile {
    host: Uuid,
    pending_client: Option<String>,
    registration: Option<Registration>,
}

impl Profile {
    fn client_id(&self) -> Option<&str> {
        self.registration
            .as_ref()
            .map(|reg| reg.client.as_str())
            .or(self.pending_client.as_deref())
    }

    fn session(&self) -> Option<&Session> {
        self.registration.as_ref()?.session.as_ref()
    }

    fn needs_refresh(&self) -> bool {
        self.session()
            .is_some_and(|session| session.expires <= SystemTime::now() + Duration::from_secs(60))
    }
}

#[derive(Serialize, Deserialize)]
struct Registration {
    client: String,
    subject: String,
    email: Option<String>,
    session: Option<Session>,
}

#[derive(Serialize, Deserialize)]
struct Session {
    access: String,
    refresh: String,
    expires: SystemTime,
    plan_enabled: bool,
}

struct Authorization {
    redirect: String,
    state: String,
    nonce: String,
    verifier: String,
}

struct Callback {
    client_id: Option<String>,
    code: String,
}

struct Pending {
    id: Uuid,
    auth: Authorization,
    started: Instant,
    _listener: oneshot::Sender<()>,
}

struct Accounts {
    file: PathBuf,
    provider: Box<dyn Provider>,
    pending: Option<Pending>,
    finished: Option<(Uuid, Result<Account>)>,
}

fn storage(error: io::Error) -> Fault {
    Fault::Storage(error.into())
}

impl Accounts {
    fn read(&self) -> Result<Profile> {
        match fs::File::open(&self.file) {
            Ok(file) => serde_json::from_reader(file).map_err(|error| {
                if error.is_io() {
                    storage(error.into())
                } else {
                    Fault::Provider("Invalid ChatGPT profile.")
                }
            }),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Profile {
                host: Uuid::new_v4(),
                pending_client: None,
                registration: None,
            }),
            Err(e) => Err(storage(e)),
        }
    }

    fn save(&self, profile: &Profile) -> Result<()> {
        let home = self
            .file
            .parent()
            .ok_or(Fault::Invalid("Invalid profile path"))?;
        let mut file = tempfile::NamedTempFile::new_in(home).map_err(storage)?;
        serde_json::to_writer(&mut file, profile)?;
        file.as_file().sync_all().map_err(storage)?;
        file.persist(&self.file).map_err(|e| storage(e.error))?;
        #[cfg(unix)]
        fs::File::open(home)
            .and_then(|dir| dir.sync_all())
            .map_err(storage)?;
        Ok(())
    }

    fn login(&mut self, redirect: String, listener: oneshot::Sender<()>) -> Result<Login> {
        let profile = self.read()?;
        if profile.client_id().is_none() {
            self.save(&profile)?;
        }
        let (url, auth) = self.provider.authorize(&profile, redirect)?;
        let id = Uuid::new_v4();
        self.pending = Some(Pending {
            id,
            auth,
            started: Instant::now(),
            _listener: listener,
        });
        self.finished = None;
        Ok(Login { id, url })
    }

    fn pending(&self, id: Uuid) -> Result<&Pending> {
        self.pending
            .as_ref()
            .filter(|p| p.id == id && p.started.elapsed() < LIFETIME)
            .ok_or(Fault::Conflict(EXPIRED))
    }

    fn poll(&self, id: Uuid) -> Result<Option<Account>> {
        if let Some((finished, result)) = &self.finished
            && *finished == id
        {
            return match result {
                Ok(account) => Ok(Some(account.clone())),
                Err(Fault::Provider(message)) => Err(Fault::Provider(message)),
                Err(_) => Err(Fault::Provider("Could not save the ChatGPT connection.")),
            };
        }
        self.pending(id)?;
        Ok(None)
    }

    fn complete(&mut self, id: Uuid, url: &str) -> Result<()> {
        let auth = &self.pending(id)?.auth;
        let params = auth.callback(url)?;
        let result = match params {
            Some(params) => self.connect(auth, params),
            None => Err(Fault::Provider("ChatGPT sign-in was declined.")),
        };
        self.pending = None;
        self.finished = Some((id, result));
        self.poll(id).map(|_| ())
    }

    fn connect(&self, auth: &Authorization, params: Callback) -> Result<Account> {
        let mut profile = self.read()?;
        let client = match (profile.client_id(), params.client_id) {
            (Some(saved), returned) if returned.as_deref().is_none_or(|id| id == saved) => saved,
            (None, Some(issued)) if openai::issued_client(&issued) => {
                profile.pending_client = Some(issued);
                self.save(&profile)?;
                profile
                    .pending_client
                    .as_deref()
                    .ok_or(Fault::Invalid("Missing client ID."))?
            }
            _ => {
                return Err(Fault::Provider(
                    "ChatGPT returned an invalid client ID. Sign in again.",
                ));
            }
        };
        let registration = self.provider.exchange(auth, client, &params.code)?;
        if profile
            .registration
            .as_ref()
            .is_some_and(|old| old.subject != registration.subject)
        {
            return Err(Fault::Provider(
                "The ChatGPT account changed. Use a separate dux profile.",
            ));
        }
        let account = registration.status();
        profile.pending_client = None;
        profile.registration = Some(registration);
        self.save(&profile)?;
        Ok(account)
    }

    fn refresh(&self, profile: &mut Profile) -> Result<()> {
        if let Some(reg) = &mut profile.registration
            && let Some(session) = &reg.session
        {
            reg.session = self.provider.refresh(&reg.client, session)?;
            self.save(profile)?;
        }
        Ok(())
    }

    fn status(&self) -> Result<Account> {
        let mut profile = self.read()?;
        if profile.needs_refresh() {
            self.refresh(&mut profile)?;
        }
        Ok(profile
            .registration
            .as_ref()
            .map_or(Account::SignedOut, Registration::status))
    }

    fn models(&self) -> Result<Vec<Model>> {
        let mut profile = self.read()?;
        let mut renewed = profile.needs_refresh();
        if renewed {
            self.refresh(&mut profile)?;
        }
        loop {
            let session = profile.session().ok_or(Fault::Conflict(NOT_CONNECTED))?;
            if !session.plan_enabled {
                return Err(Fault::Conflict(
                    "Sign in again and allow dux to use your ChatGPT plan.",
                ));
            }
            match self.provider.models(&session.access)? {
                ModelResponse::Available(models) => return Ok(models),
                ModelResponse::Unauthorized if renewed => {
                    return Err(Fault::Provider(
                        "ChatGPT rejected the renewed session. Sign in again.",
                    ));
                }
                ModelResponse::Unauthorized => {
                    self.refresh(&mut profile)?;
                    renewed = true;
                }
            }
        }
    }

    fn logout(&mut self) -> Result<Logout> {
        self.pending = None;
        self.finished = None;
        let mut profile = self.read()?;
        let mut revocation_confirmed = true;
        if let Some(reg) = &mut profile.registration
            && let Some(session) = reg.session.take()
        {
            revocation_confirmed = self.provider.revoke(&reg.client, &session.refresh);
            reg.email = None;
            self.save(&profile)?;
        }
        Ok(Logout {
            revocation_confirmed,
        })
    }
}

impl Registration {
    fn status(&self) -> Account {
        match &self.session {
            None => Account::SignedOut,
            Some(session) => Account::Connected {
                email: self.email.clone(),
                plan_enabled: session.plan_enabled,
            },
        }
    }
}

impl Authorization {
    fn callback(&self, url: &str) -> Result<Option<Callback>> {
        let invalid = Fault::Invalid("Paste the full callback URL for this sign-in.");
        let query = url
            .trim()
            .strip_prefix(&self.redirect)
            .and_then(|s| s.strip_prefix('?'))
            .filter(|s| s.len() <= 4096 && !s.contains('#'))
            .ok_or(invalid)?;
        let (mut state, mut client_id, mut code, mut error) = (None, None, None, None);
        for (k, v) in form_urlencoded::parse(query.as_bytes()) {
            let item = match k.as_ref() {
                "code" => &mut code,
                "client_id" => &mut client_id,
                "state" => &mut state,
                "error" => &mut error,
                _ => continue,
            };
            if v.is_empty() || item.replace(v.into_owned()).is_some() {
                return Err(Fault::Invalid("Invalid sign-in callback."));
            }
        }
        if state.as_ref() != Some(&self.state) {
            return Err(Fault::Invalid("The URL belongs to another sign-in."));
        }
        if error.is_some() {
            return Ok(None);
        }
        Ok(Some(Callback {
            client_id,
            code: code.ok_or(Fault::Invalid("Missing sign-in code."))?,
        }))
    }
}

async fn start(State(service): State<Service>) -> Result<Json<Login>> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .map_err(storage)?;
    let redirect = format!(
        "http://{}/auth/callback",
        listener.local_addr().map_err(storage)?
    );
    let (stop, closed) = oneshot::channel();
    let callback = redirect.clone();
    let login = service.call(move |a| a.login(redirect, stop)).await?;
    let worker = Arc::downgrade(&service);
    let id = login.id;
    let router = Router::new().route(
        "/auth/callback",
        get(move |RawQuery(query): RawQuery| async move {
            let result = browser_callback(worker, id, callback, query).await;
            let (status, message) = match result {
                Ok(()) => (StatusCode::OK, "ChatGPT connected. Return to dux."),
                Err(_) => (
                    StatusCode::BAD_REQUEST,
                    "Could not connect. Return to dux to check sign-in.",
                ),
            };
            (
                status,
                [
                    (header::CACHE_CONTROL, "no-store"),
                    (header::REFERRER_POLICY, "no-referrer"),
                ],
                message,
            )
        }),
    );
    tokio::spawn(async move {
        let server = axum::serve(listener, router).with_graceful_shutdown(async move {
            tokio::select! {
                _ = closed => (),
                _ = tokio::time::sleep(LIFETIME) => (),
            }
        });
        if let Err(error) = server.await {
            eprintln!("Cannot receive the ChatGPT callback: {error}");
        }
    });
    Ok(Json(login))
}

async fn browser_callback(
    worker: Weak<Worker<Accounts>>,
    id: Uuid,
    redirect: String,
    query: Option<String>,
) -> Result<()> {
    let service = worker.upgrade().ok_or(Fault::Conflict(EXPIRED))?;
    let query = query.ok_or(Fault::Invalid("Missing sign-in parameters."))?;
    service
        .call(move |a| a.complete(id, &format!("{redirect}?{query}")))
        .await
}

pub(super) fn routes(
    home: &std::path::Path,
    url: String,
) -> Result<(Router, JoinHandle<()>, responses::Responses)> {
    let (router, worker, service) = build(home, Box::new(openai::OpenAi::new()));
    Ok((router, worker, responses::Responses::new(service, url)?))
}

fn build(home: &std::path::Path, provider: Box<dyn Provider>) -> (Router, JoinHandle<()>, Service) {
    let (queue, receiver) = mpsc::sync_channel::<crate::Job<Accounts>>(8);
    let mut accounts = Accounts {
        file: home.join("chatgpt.json"),
        provider,
        pending: None,
        finished: None,
    };
    let worker = tokio::task::spawn_blocking(move || {
        for job in receiver {
            job(&mut accounts);
        }
    });
    let service = Arc::new(Worker(queue));
    let router = Router::new()
        .route("/v1/chatgpt/login", post(start))
        .route(
            "/v1/chatgpt/login/{id}",
            get(
                |State(s): State<Service>, Path(id): Path<Uuid>| async move {
                    s.call(move |a| a.poll(id).map(Json)).await
                },
            )
            .post(
                |State(s): State<Service>,
                 Path(id): Path<Uuid>,
                 Json(input): Json<LoginRedirect>| async move {
                    s.call(move |a| a.complete(id, &input.url).map(Json)).await
                },
            )
            .delete(
                |State(s): State<Service>, Path(id): Path<Uuid>| async move {
                    s.call(move |a| {
                        a.pending(id)?;
                        a.pending = None;
                        Ok(StatusCode::NO_CONTENT)
                    })
                    .await
                },
            ),
        )
        .route(
            "/v1/chatgpt/status",
            get(|State(s): State<Service>| async move { s.call(|a| a.status().map(Json)).await }),
        )
        .route(
            "/v1/chatgpt/models",
            get(|State(s): State<Service>| async move { s.call(|a| a.models().map(Json)).await }),
        )
        .route(
            "/v1/chatgpt/logout",
            post(|State(s): State<Service>| async move { s.call(|a| a.logout().map(Json)).await }),
        )
        .with_state(service.clone());
    (router, worker, service)
}
