use super::{Client, Result};
use dux_protocol::{Control, Prompt, Run, RunId, SkillInfo, Steer};

pub struct Chat<'a> {
    client: &'a Client,
    space: i64,
}

impl Client {
    pub fn chat(&self, space: i64) -> Chat<'_> {
        Chat {
            client: self,
            space,
        }
    }
}

impl Chat<'_> {
    /// Returns as soon as the server persists the task. Use follow_space for the reply.
    pub fn send(&self, input: &Prompt) -> Result<Run> {
        Ok(self
            .client
            .post(&format!("spaces/{}/messages", self.space), input)?
            .read_json()?)
    }

    pub fn skills(&self) -> Result<Vec<SkillInfo>> {
        Ok(self
            .client
            .get(&format!("spaces/{}/skills", self.space))?
            .read_json()?)
    }

    pub fn cancel(&self, id: RunId, input: &Control) -> Result<Run> {
        Ok(self
            .client
            .post(&format!("spaces/{}/runs/{id}/cancel", self.space), input)?
            .read_json()?)
    }

    pub fn resume(&self, id: RunId, input: &Control) -> Result<Run> {
        Ok(self
            .client
            .post(&format!("spaces/{}/runs/{id}/resume", self.space), input)?
            .read_json()?)
    }

    pub fn steer(&self, id: RunId, input: &Steer) -> Result<Run> {
        Ok(self
            .client
            .post(&format!("spaces/{}/runs/{id}/steer", self.space), input)?
            .read_json()?)
    }
}
