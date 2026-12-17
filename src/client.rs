use crate::{
    Result,
    local::{self, Endpoint},
    protocol::{Decision, Run, RunId, Start, Status},
};
use std::{
    env,
    fs::{File, TryLockError},
    io::{self, BufRead, BufReader, Read},
    path::Path,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};
use ureq::{Agent, Body, http::Response};

pub struct Client {
    agent: Agent,
    endpoint: Endpoint,
}

fn launch(home: &Path) -> Result<()> {
    let log = File::options()
        .create(true)
        .append(true)
        .open(home.join("server.log"))?;
    let mut command = Command::new(env::current_exe()?);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x00000008);
    }
    let mut child = command
        .args(["serve", "--detached"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(log)
        .spawn()?;
    thread::spawn(move || {
        if let Err(error) = child.wait() {
            eprintln!("Cannot wait for server: {error}");
        }
    });
    Ok(())
}

fn vacant(home: &Path) -> Result<Option<File>> {
    let lease = local::lock(&home.join("server.lock"))?;
    match lease.try_lock() {
        Ok(()) => Ok(Some(lease)),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(error)) => Err(error.into()),
    }
}

impl Client {
    pub fn connect(home: &Path, autostart: bool) -> Result<Self> {
        let startup = local::lock(&home.join("startup.lock"))?;
        startup.lock()?;
        if let Some(lease) = vacant(home)? {
            if !autostart {
                return Err("The dux server is stopped".into());
            }
            let stale = home.join("server.json");
            if stale.try_exists()? {
                std::fs::remove_file(stale)?;
            }
            drop(lease);
            launch(home)?;
        }
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Ok(client) = Self::discover(home)
                && client.get("health").is_ok()
            {
                return Ok(client);
            }
            if Instant::now() >= deadline {
                return Err(format!(
                    "Server unavailable. See {}",
                    home.join("server.log").display()
                )
                .into());
            }
            thread::sleep(Duration::from_millis(40));
        }
    }

    pub fn discover(home: &Path) -> Result<Self> {
        let endpoint = Endpoint::read(home)?;
        if vacant(home)?.is_some() {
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
            self.agent
                .get(self.url(route))
                .header("Authorization", self.authorization())
                .call()?,
        )
    }

    fn post(&self, route: &str, data: impl serde::Serialize) -> Result<Body> {
        check(
            self.agent
                .post(self.url(route))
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
        Ok(self
            .post(&format!("runs/{id}/decision"), Decision { approval, allow })?
            .read_json()?)
    }

    pub fn export(&self, id: RunId) -> Result<String> {
        Ok(self.get(&format!("runs/{id}/handoff"))?.read_to_string()?)
    }

    pub fn stop(&self, home: &Path) -> Result<()> {
        self.post("stop", ())?;
        let deadline = Instant::now() + Duration::from_secs(5);
        while vacant(home)?.is_none() {
            if Instant::now() >= deadline {
                return Err("Server is still shutting down".into());
            }
            thread::sleep(Duration::from_millis(25));
        }
        Ok(())
    }

    pub fn follow(
        &self,
        id: Option<RunId>,
        mut update: impl FnMut(Option<Run>) -> Result<()>,
    ) -> Result<()> {
        let route = id.map_or_else(|| "events".to_string(), |id| format!("runs/{id}/events"));
        let mut reader = BufReader::new(self.get(&route)?.into_reader());
        let mut line = String::new();
        loop {
            line.clear();
            if reader.by_ref().take(16384).read_line(&mut line)? == 0 {
                return Err(io::Error::from(io::ErrorKind::UnexpectedEof).into());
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

fn check(mut response: Response<Body>) -> Result<Body> {
    if !response.status().is_success() {
        return Err(format!(
            "{} {}",
            response.status(),
            response
                .body_mut()
                .with_config()
                .limit(4096)
                .read_to_string()?
        )
        .into());
    }
    Ok(response.into_body())
}
