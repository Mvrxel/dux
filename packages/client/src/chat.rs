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
        self.client
            .post_json(&format!("spaces/{}/messages", self.space), input)
    }

    pub fn skills(&self) -> Result<Vec<SkillInfo>> {
        self.client
            .get_json(&format!("spaces/{}/skills", self.space))
    }

    pub fn cancel(&self, id: RunId, input: &Control) -> Result<Run> {
        self.client
            .post_json(&format!("spaces/{}/runs/{id}/cancel", self.space), input)
    }

    pub fn resume(&self, id: RunId, input: &Control) -> Result<Run> {
        self.client
            .post_json(&format!("spaces/{}/runs/{id}/resume", self.space), input)
    }

    pub fn steer(&self, id: RunId, input: &Steer) -> Result<Run> {
        self.client
            .post_json(&format!("spaces/{}/runs/{id}/steer", self.space), input)
    }
}
