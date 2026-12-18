use super::{Client, Result};
use dux_protocol::{Call, Execute, Publish, Run, RunId, Save, Schedule, Scheduled};

pub struct Code<'a> {
    client: &'a Client,
    space: i64,
}

impl Client {
    pub fn code(&self, space: i64) -> Code<'_> {
        Code {
            client: self,
            space,
        }
    }
}

impl Code<'_> {
    fn path(&self, route: &str) -> String {
        format!("spaces/{}/{route}", self.space)
    }

    /// Returns as soon as the server persists the run. Reuse the same input on retry.
    pub fn execute(&self, input: &Execute) -> Result<Run> {
        self.client.post_json(&self.path("code"), input)
    }

    pub fn runs(&self) -> Result<Vec<RunId>> {
        self.client.get_json(&self.path("code"))
    }

    pub fn calls(&self, run: RunId) -> Result<Vec<Call>> {
        self.client
            .get_json(&self.path(&format!("runs/{run}/calls")))
    }

    pub fn scripts(&self) -> Result<Vec<String>> {
        self.client.get_json(&self.path("scripts"))
    }

    pub fn save(&self, input: &Save) -> Result<String> {
        self.client.post_json(&self.path("scripts"), input)
    }

    pub fn publish(&self, script: &str) -> Result<String> {
        self.client.post_json(
            &self.path("scripts/publish"),
            Publish {
                script: script.into(),
            },
        )
    }

    pub fn schedule(&self, input: &Schedule) -> Result<Scheduled> {
        self.client.post_json(&self.path("schedules"), input)
    }

    pub fn schedules(&self) -> Result<Vec<Scheduled>> {
        self.client.get_json(&self.path("schedules"))
    }

    pub fn remove(&self, id: i64) -> Result<()> {
        self.client
            .post(&self.path(&format!("schedules/{id}/remove")), ())?;
        Ok(())
    }
}
