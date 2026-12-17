pub mod chatgpt;

use dux_local::{Endpoint, try_server_lock};
use dux_protocol::{Decision, OpenSpace, Run, RunId, Space, SpaceSnapshot, Start, Status, Steer};
use std::{
    io::{self, BufRead, BufReader, Read},
    path::Path,
    thread,
    time::{Duration, Instant},
};
use ureq::{Agent, Body, http::Response};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

pub struct Client {
    agent: Agent,
    endpoint: Endpoint,
}

impl Client {
    pub fn health(&self) -> Result<()> {
        self.get("health")?;
        Ok(())
    }

    pub fn discover(home: &Path) -> Result<Self> {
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
        Ok(Self { agent, endpoint })
    }

    fn url(&self, route: &str) -> String {
        format!("http://127.0.0.1:{}/v1/{route}", self.endpoint.port)
    }

    fn authorization(&self) -> String {
        format!("Bearer {}", self.endpoint.token)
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
                .send_json(data)?,
        )
    }

    pub fn start(&self, start: Start) -> Result<Run> {
        Ok(self.post("runs", start)?.read_json()?)
    }

    pub fn show(&self, id: RunId) -> Result<Run> {
        Ok(self.get(&format!("runs/{id}"))?.read_json()?)
    }

    pub fn decide(&self, id: RunId, allow: bool) -> Result<Run> {
        let Status::AwaitingApproval { approval } = self.show(id)?.status else {
            return Err("This run has no pending approval".into());
        };
        self.answer(id, Decision { approval, allow })
    }

    /// Answers the approval the caller was shown. The server refuses it once that approval is stale.
    pub fn answer(&self, id: RunId, decision: Decision) -> Result<Run> {
        Ok(self
            .post(&format!("runs/{id}/decision"), decision)?
            .read_json()?)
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

    pub fn open_space(&self, directory: &Path, name: &str) -> Result<Space> {
        Ok(self
            .post(
                "spaces",
                OpenSpace {
                    directory: directory.to_owned(),
                    name: name.to_owned(),
                },
            )?
            .read_json()?)
    }

    pub fn space(&self, id: i64, focus: Option<RunId>) -> Result<SpaceSnapshot> {
        Ok(self
            .get(&format!("spaces/{id}{}", focus_query(focus)))?
            .read_json()?)
    }

    pub fn start_in(&self, space: i64, start: Start) -> Result<Run> {
        Ok(self
            .post(&format!("spaces/{space}/runs"), start)?
            .read_json()?)
    }

    pub fn steer(&self, space: i64, id: RunId, steer: Steer) -> Result<Run> {
        Ok(self
            .post(&format!("spaces/{space}/runs/{id}/steer"), steer)?
            .read_json()?)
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
            if reader.by_ref().take(512 * 1024).read_line(&mut line)? == 0 {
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
        return Err(format!("{status} {message}").into());
    }
    Ok(response.into_body())
}
