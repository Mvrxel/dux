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
        Ok(self.client.post(&self.path("code"), input)?.read_json()?)
    }

    pub fn runs(&self) -> Result<Vec<RunId>> {
        Ok(self.client.get(&self.path("code"))?.read_json()?)
    }

    pub fn calls(&self, run: RunId) -> Result<Vec<Call>> {
        Ok(self
            .client
            .get(&self.path(&format!("runs/{run}/calls")))?
            .read_json()?)
    }

    pub fn scripts(&self) -> Result<Vec<String>> {
        Ok(self.client.get(&self.path("scripts"))?.read_json()?)
    }

    pub fn save(&self, input: &Save) -> Result<String> {
        Ok(self
            .client
            .post(&self.path("scripts"), input)?
            .read_json()?)
    }

    pub fn publish(&self, script: &str) -> Result<String> {
        Ok(self
            .client
            .post(
                &self.path("scripts/publish"),
                Publish {
                    script: script.into(),
                },
            )?
            .read_json()?)
    }

    pub fn schedule(&self, input: &Schedule) -> Result<Scheduled> {
        Ok(self
            .client
            .post(&self.path("schedules"), input)?
            .read_json()?)
    }

    pub fn schedules(&self) -> Result<Vec<Scheduled>> {
        Ok(self.client.get(&self.path("schedules"))?.read_json()?)
    }

    pub fn remove(&self, id: i64) -> Result<()> {
        self.client
            .post(&self.path(&format!("schedules/{id}/remove")), ())?;
        Ok(())
    }
}
