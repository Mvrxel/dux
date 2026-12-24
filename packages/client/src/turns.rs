use crate::{Client, Result, check, outbox::Outbox};
use dux_protocol::{
    AccountState, Approvals, Entry, Listing, OpenProject, PersonalSpace, Profile, Receipt,
    Repositories, RunId, Space, Turn,
};
use uuid::Uuid;

use dux_protocol::{
    Decision,
    approval::{Approval, Choice, ProjectLink, Recorded},
};

/// The server has no ChatGPT account that can answer. Nothing was sent.
#[derive(Debug)]
pub struct SignInRequired;

impl std::fmt::Display for SignInRequired {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Sign in to ChatGPT and enable your plan to send messages.")
    }
}
impl std::error::Error for SignInRequired {}

impl Client {
    pub fn create_robot(&self, input: &dux_protocol::CreateRobot) -> Result<Space> {
        self.post_json("robots", input)
    }

    pub fn pending_approvals(&self, space: i64) -> Result<Vec<Approval>> {
        self.get_json(&format!("spaces/{space}/approvals"))
    }

    pub fn approval(&self, id: Uuid) -> Result<Approval> {
        self.get_json(&format!("approvals/{id}"))
    }

    pub fn decide_approval(&self, id: Uuid, choice: Choice) -> Result<Recorded> {
        self.post_json(&format!("approvals/{id}/decisions"), choice)
    }

    pub fn answer_personal(&self, decision: Decision) -> Result<Recorded> {
        let proposal = self.approval(decision.approval)?;
        self.decide_approval(
            decision.approval,
            Choice {
                request_id: Uuid::new_v4(),
                attempt_id: proposal.attempt_id,
                expected_revision: proposal.revision,
                allow: decision.allow,
            },
        )
    }

    /// Decides what a conversation is waiting for. A proposal keeps its own record.
    /// Other operations wait on the run itself.
    pub fn answer_conversation(&self, run: RunId, decision: Decision) -> Result<()> {
        if self.approval(decision.approval).is_ok() {
            self.answer_personal(decision)?;
        } else {
            self.answer(run, decision)?;
        }
        Ok(())
    }

    pub fn pull_request(&self, space: i64) -> Result<dux_protocol::pull_request::View> {
        self.get_json(&format!("spaces/{space}/pull-request"))
    }

    pub fn projects(&self, space: i64) -> Result<Vec<Space>> {
        self.get_json(&format!("spaces/{space}/projects"))
    }

    pub fn link_project(&self, space: i64, input: ProjectLink) -> Result<Vec<Space>> {
        self.post_json(&format!("spaces/{space}/projects"), input)
    }

    pub fn profile(&self) -> Result<Profile> {
        self.get_json("profile")
    }

    pub fn select_model(&self, model: &str) -> Result<()> {
        self.put("profile/model", &serde_json::json!({"model":model}))
    }

    pub fn set_approvals(&self, mode: Approvals) -> Result<()> {
        self.put("profile/approvals", &serde_json::json!({"approvals":mode}))
    }

    /// Chooses the folder on the server where new requests in this space work.
    pub fn set_folder(&self, space: i64, directory: Option<&std::path::Path>) -> Result<()> {
        self.put(
            &format!("spaces/{space}/folder"),
            &serde_json::json!({"directory":directory}),
        )
    }

    /// Opens a project's first space, or adds a named one to it.
    pub fn add_project(&self, directory: &std::path::Path, name: Option<&str>) -> Result<Space> {
        self.post_json(
            "projects",
            OpenProject {
                request_id: Uuid::new_v4(),
                directory: directory.to_owned(),
                name: name.map(Into::into),
            },
        )
    }

    /// Lists the folders inside a folder on the server. `~` is the home of its account.
    pub fn folders(&self, path: &str) -> Result<Listing> {
        let mut query = String::from("folders?path=");
        for byte in path.bytes() {
            if byte.is_ascii_alphanumeric() || b"/-_.~".contains(&byte) {
                query.push(char::from(byte));
            } else {
                query.push_str(&format!("%{byte:02X}"));
            }
        }
        self.get_json(&query)
    }

    /// Git repositories on the server that someone without a project may want to open.
    pub fn repositories(&self) -> Result<Repositories> {
        self.get_json("repositories")
    }

    /// One run and its recent activity, including a helper's private work.
    pub fn entry(&self, space: i64, id: RunId) -> Result<Entry> {
        self.get_json(&format!("spaces/{space}/runs/{id}"))
    }

    fn put(&self, route: &str, input: &serde_json::Value) -> Result<()> {
        check(
            route,
            self.agent
                .put(self.url(route))
                .header("Authorization", self.authorization())
                .header("Content-Type", "application/json")
                .send(serde_json::to_vec(input)?)?,
        )?;
        Ok(())
    }

    pub fn personal_space(&self, name: &str) -> Result<Space> {
        let profile = self.verified_profile()?;
        let view = self.home(profile.main_space_id)?;
        let mut found = view
            .spaces
            .into_iter()
            .filter(|space| space.name.eq_ignore_ascii_case(name));
        if let Some(space) = found.next() {
            if found.next().is_none() {
                return Ok(space);
            }
            // Projects can reuse a name. The space outside every project wins.
            return self
                .space(profile.main_space_id, None)?
                .spaces
                .into_iter()
                .find(|s| s.folder.is_none() && s.name.eq_ignore_ascii_case(name))
                .map(|s| Space {
                    id: s.id,
                    name: s.name,
                })
                .ok_or_else(|| {
                    format!(
                        "Several projects have a space called “{name}”. Open it in the desktop app."
                    )
                    .into()
                });
        }
        self.create_space(name)
    }

    /// Creates a personal space outside every project.
    pub fn create_space(&self, name: &str) -> Result<Space> {
        self.post_json(
            "spaces",
            PersonalSpace {
                request_id: Uuid::new_v4(),
                name: name.into(),
            },
        )
    }

    pub fn turn(&self, space: i64, input: &Turn) -> Result<Receipt> {
        if !input.valid() {
            return Err("Enter a message of up to 16 KiB.".into());
        }
        let profile = self.verified_profile()?;
        if !profile.features.iter().any(|f| f == "turns") {
            return Err("This server does not support personal conversations.".into());
        }
        let outbox = Outbox::for_client(self, &profile)?;
        outbox.save(space, input)?;
        match self.deliver_turn(&outbox, space, input, false) {
            Err(error) if self.remote() && error.is::<ureq::Error>() => {
                Err("Saved on this device. Dux will retry when you reconnect.".into())
            }
            result => result,
        }
    }

    fn deliver_turn(
        &self,
        outbox: &Outbox,
        space: i64,
        input: &Turn,
        recovery: bool,
    ) -> Result<Receipt> {
        let route = format!("spaces/{space}/turns");
        let mut response = self
            .agent
            .post(self.url(&route))
            .header("Authorization", self.authorization())
            .header("Content-Type", "application/json")
            .send(serde_json::to_vec(input)?)?;
        if !response.status().is_success() {
            if !recovery
                && (response.status().is_client_error() || response.status().as_u16() == 503)
            {
                outbox.remove(input.request_id)?;
            }
            let status = response.status();
            let body = response
                .body_mut()
                .with_config()
                .limit(4096)
                .read_to_string()?;
            if let Ok(problem) = serde_json::from_str::<serde_json::Value>(&body) {
                let field = |name| problem.get(name).and_then(|v| v.as_str());
                if field("code") == Some("setup_required") {
                    return Err(SignInRequired.into());
                }
                if let Some(message) = field("message") {
                    return Err(message.to_owned().into());
                }
            }
            return Err(format!("{status} {body}").into());
        }
        let receipt: Receipt = response.body_mut().read_json()?;
        if receipt.request_id != input.request_id {
            return Err("Unexpected receipt from dux".into());
        }
        outbox.remove(input.request_id)?;
        Ok(receipt)
    }

    pub fn recover_turns(&self) -> Result<usize> {
        if !self.home.join("outbox").try_exists()? {
            return Ok(0);
        }
        let profile = self.profile()?;
        if profile.account != AccountState::Ready {
            return Ok(0);
        }
        let outbox = Outbox::for_client(self, &profile)?;
        let mut recovered = 0;
        for id in outbox.pending()?.into_iter().take(64) {
            let item = match outbox.read(id) {
                Ok(item) => item,
                Err(e)
                    if e.downcast_ref::<std::io::Error>()
                        .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound) =>
                {
                    continue;
                }
                Err(e) => return Err(e),
            };
            self.deliver_turn(&outbox, item.space, &item.turn, true)?;
            recovered += 1;
        }
        Ok(recovered)
    }
}
