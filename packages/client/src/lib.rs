pub mod chat;
pub mod chatgpt;
pub mod code;
pub mod connection;
pub mod live;
mod outbox;
pub mod tasks;
mod turns;
pub use turns::SignInRequired;
pub mod workspace;

use dux_local::{Endpoint, try_server_lock};
use dux_protocol::{Decision, OpenSpace, Run, RunId, Space, SpaceSnapshot, Start, Status, Steer};
use std::{
    io::{self, BufRead, BufReader, Read},
    path::Path,
    thread,
    time::{Duration, Instant},
};
use ureq::{Agent, Body, http::Response};

type Error = Box<dyn std::error::Error + Send + Sync>;
type Result<T> = std::result::Result<T, Error>;

pub struct Client {
    home: std::path::PathBuf,
    agent: Agent,
    target: connection::Target,
    port: u16,
    token: Option<uuid::Uuid>,
    link: Option<std::sync::Arc<connection::Link>>,
}

impl Client {
    pub fn health(&self) -> Result<()> {
        self.get("health")?;
        Ok(())
    }

    pub fn discover(home: &Path) -> Result<Self> {
        connection::Target::discover(home)
    }

    pub fn local(home: &Path) -> Result<Self> {
        let endpoint = Endpoint::read(home)?;
        if try_server_lock(home)?.is_some() {
            return Err("The dux server is stopped".into());
        }
        let agent = Agent::config_builder()
            .proxy(None)
            .max_redirects(0)
            .http_status_as_error(false)
            .timeout_connect(Some(Duration::from_secs(1)))
            .timeout_recv_response(Some(Duration::from_secs(5)))
            .timeout_per_read(Some(Duration::from_secs(10)))
            .build()
            .into();
        Ok(Self {
            agent,
            target: connection::Target::local(home),
            port: endpoint.port,
            token: Some(endpoint.token),
            link: None,
            home: home.to_owned(),
        })
    }

    fn url(&self, route: &str) -> String {
        let scheme = if self.remote() { "https" } else { "http" };
        format!("{scheme}://127.0.0.1:{}/v1/{route}", self.port)
    }

    fn authorization(&self) -> String {
        self.token
            .map_or_else(|| "Device".into(), |token| format!("Bearer {token}"))
    }

    fn get(&self, route: &str) -> Result<Body> {
        check(
            route,
            self.agent
                .get(self.url(route))
                .config()
                .timeout_recv_response(Some(response_timeout(route)))
                .build()
                .header("Authorization", self.authorization())
                .call()?,
        )
    }

    fn post(&self, route: &str, data: impl serde::Serialize) -> Result<Body> {
        check(
            route,
            self.agent
                .post(self.url(route))
                .config()
                .timeout_recv_response(Some(response_timeout(route)))
                .build()
                .header("Authorization", self.authorization())
                .header("Content-Type", "application/json")
                .send(serde_json::to_vec(&data)?)?,
        )
    }

    fn delete(&self, route: &str) -> Result<Body> {
        check(
            route,
            self.agent
                .delete(self.url(route))
                .config()
                .timeout_recv_response(Some(response_timeout(route)))
                .build()
                .header("Authorization", self.authorization())
                .call()?,
        )
    }

    fn get_json<T: serde::de::DeserializeOwned>(&self, route: &str) -> Result<T> {
        Ok(self.get(route)?.read_json()?)
    }

    fn post_json<T: serde::de::DeserializeOwned>(
        &self,
        route: &str,
        data: impl serde::Serialize,
    ) -> Result<T> {
        Ok(self.post(route, data)?.read_json()?)
    }

    pub fn start(&self, start: Start) -> Result<Run> {
        self.post_json("runs", start)
    }

    pub fn show(&self, id: RunId) -> Result<Run> {
        self.get_json(&format!("runs/{id}"))
    }

    pub fn decide(&self, id: RunId, allow: bool) -> Result<Run> {
        let Status::AwaitingApproval { approval } = self.show(id)?.status else {
            return Err("This run has no pending approval".into());
        };
        self.answer(id, Decision { approval, allow })
    }

    /// Answers the approval the caller was shown. The server refuses it once that approval is stale.
    pub fn answer(&self, id: RunId, decision: Decision) -> Result<Run> {
        self.post_json(&format!("runs/{id}/decision"), decision)
    }

    pub fn export(&self, id: RunId) -> Result<String> {
        Ok(self.get(&format!("runs/{id}/handoff"))?.read_to_string()?)
    }

    pub fn stop(&self, home: &Path) -> Result<()> {
        self.post("stop", ())?;
        let deadline = Instant::now() + Duration::from_secs(5);
        while try_server_lock(home)?.is_none() {
            if Instant::now() >= deadline {
                return Err("Server is still shutting down".into());
            }
            thread::sleep(Duration::from_millis(25));
        }
        Ok(())
    }

    pub fn open_project(&self, path: &Path) -> Result<Space> {
        if self.remote() {
            if !path.is_absolute() {
                return Err("Enter a full folder path on the server.".into());
            }
            self.open_space(path, "default")
        } else {
            self.open_space(&path.canonicalize()?, "default")
        }
    }

    pub fn open_space(&self, directory: &Path, name: &str) -> Result<Space> {
        self.post_json(
            "spaces",
            OpenSpace {
                directory: directory.to_owned(),
                name: name.to_owned(),
            },
        )
    }

    pub fn space(&self, id: i64, focus: Option<RunId>) -> Result<SpaceSnapshot> {
        self.get_json(&format!("spaces/{id}{}", focus_query(focus)))
    }

    pub fn start_in(&self, space: i64, start: Start) -> Result<Run> {
        self.post_json(&format!("spaces/{space}/runs"), start)
    }

    pub fn steer(&self, space: i64, id: RunId, steer: Steer) -> Result<Run> {
        self.chat(space).steer(id, &steer)
    }

    pub fn follow_space(
        &self,
        id: i64,
        focus: Option<RunId>,
        update: impl FnMut(SpaceSnapshot) -> Result<()>,
        stop: impl FnMut() -> bool,
    ) -> Result<()> {
        self.stream(
            &format!("spaces/{id}/events{}", focus_query(focus)),
            update,
            stop,
        )
    }

    pub fn follow(
        &self,
        id: Option<RunId>,
        update: impl FnMut(Option<Run>) -> Result<()>,
    ) -> Result<()> {
        let route = id.map_or_else(|| "events".to_string(), |id| format!("runs/{id}/events"));
        self.stream(&route, update, || false)
    }

    fn stream<T: serde::de::DeserializeOwned>(
        &self,
        route: &str,
        mut update: impl FnMut(T) -> Result<()>,
        mut stop: impl FnMut() -> bool,
    ) -> Result<()> {
        let mut reader = BufReader::new(self.get(route)?.into_reader());
        let mut line = String::new();
        loop {
            line.clear();
            if reader.by_ref().take(2 * 1024 * 1024).read_line(&mut line)? == 0 {
                return Err(io::Error::from(io::ErrorKind::UnexpectedEof).into());
            }
            if stop() {
                return Ok(());
            }
            if !line.ends_with('\n') {
                return Err("Incomplete or oversized server event".into());
            }
            if let Some(data) = line.strip_prefix("data:") {
                update(serde_json::from_str(data)?)?;
            }
        }
    }
}

fn focus_query(focus: Option<RunId>) -> String {
    focus.map_or_else(String::new, |id| format!("?focus={id}"))
}

fn response_timeout(route: &str) -> Duration {
    Duration::from_secs(if route == "chatgpt/models" {
        35
    } else if route.starts_with("chatgpt/") {
        30
    } else {
        5
    })
}

fn check(route: &str, mut response: Response<Body>) -> Result<Body> {
    if !response.status().is_success() {
        let status = response.status();
        let message = response
            .body_mut()
            .with_config()
            .limit(4096)
            .read_to_string()?;
        if route.starts_with("chatgpt/") {
            if status.as_u16() == 404 {
                return Err(
                    "ChatGPT commands require a newer server. Restart the dux server and try again.".into(),
                );
            }
            if !message.is_empty() {
                return Err(message.into());
            }
        }
        if route.starts_with("folders") || route == "projects" {
            return Err(if message.is_empty() {
                "Update dux on the server to browse its folders.".into()
            } else {
                message.into()
            });
        }
        return Err(format!("{status} {message}").into());
    }
    Ok(response.into_body())
}
