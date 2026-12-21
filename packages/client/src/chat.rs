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
    /// Returns as soon as the server persists the task. The live view carries the reply.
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

/// Which messages the composer shows when a draft starts.
#[derive(Clone, Copy)]
pub enum DraftFocus {
    VisibleRuns,
    CurrentChat,
}

impl DraftFocus {
    pub fn message_id(self, page: &dux_protocol::SpaceSnapshot) -> Option<uuid::Uuid> {
        let chat = page
            .entries
            .last()
            .and_then(|entry| entry.run.chat.as_ref());
        page.messages
            .iter()
            .rev()
            .map(|part| &part.message)
            .find(|message| match self {
                Self::VisibleRuns => page
                    .entries
                    .iter()
                    .any(|entry| entry.run.id == message.run_id),
                Self::CurrentChat => chat.is_some_and(|chat| {
                    chat.messages
                        .iter()
                        .any(|old| message.id == old.id || message.reply_to == Some(old.id))
                }),
            })
            .map(|message| message.id)
    }

    /// Keep a draft anchored to the first snapshot even as new replies arrive.
    pub fn update(
        self,
        attention: &mut Option<dux_protocol::Attention>,
        page: Option<&dux_protocol::SpaceSnapshot>,
        empty: bool,
    ) {
        if empty {
            *attention = None;
        } else if attention.is_none() {
            *attention = page.map(|page| dux_protocol::Attention {
                message_id: self.message_id(page),
                seen_through: page.sequence,
            });
        }
    }
}

/// Whether a reply to `target` needs to name it. A reply that follows its question, or another
/// answer to the same question, already reads in place.
pub fn apart(last: Option<&dux_protocol::Message>, target: uuid::Uuid) -> bool {
    last.is_none_or(|prior| prior.id != target && prior.reply_to != Some(target))
}
