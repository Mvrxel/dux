mod openai;
mod responses;
mod routes;
mod storage;

use crate::{Fault, Result, Worker};
use dux_protocol::{Account, Login, Logout, Model};
pub(super) use routes::routes;
use serde::{Deserialize, Serialize};
use std::{
    io,
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant, SystemTime},
};
use tokio::sync::oneshot;
use uuid::Uuid;

pub(crate) const GPT_6_3_ASTRA: &str = "gpt-6.3-astra";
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
        let invalid =
            Fault::Invalid("Paste the whole address of that page, starting with http://127.0.0.1.");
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
