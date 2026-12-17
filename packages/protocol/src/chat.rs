use crate::{RunId, Steer};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Prompt {
    #[serde(default)]
    pub skills: Vec<String>,
    pub request_id: Uuid,
    pub model: String,
    pub text: String,
}

impl Prompt {
    pub fn new(model: impl Into<String>, text: impl Into<String>) -> Self {
        Self {
            request_id: Uuid::new_v4(),
            model: model.into(),
            skills: Vec::new(),
            text: text.into(),
        }
    }
}

impl Steer {
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            request_id: Uuid::new_v4(),
            text: text.into(),
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    User,
    Assistant,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Message {
    pub id: Uuid,
    pub run_id: RunId,
    pub reply_to: Option<Uuid>,
    pub role: Role,
    pub text: String,
}

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Chat {
    #[serde(default)]
    pub skills: Vec<String>,
    pub model: String,
    pub attempt_id: Uuid,
    pub messages: Vec<Message>,
    pub error: Option<String>,
}

impl Chat {
    pub fn answer(&self) -> &str {
        self.messages
            .last()
            .filter(|m| m.role == Role::Assistant)
            .map_or("", |m| m.text.as_str())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct SkillInfo {
    pub name: String,
    pub description: String,
}
