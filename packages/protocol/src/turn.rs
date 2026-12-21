use crate::{Attention, RunId};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub const MAX_TURN: usize = 16 * 1024;

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AccountState {
    Ready,
    SetupRequired,
    LimitReached,
}

/// When the host stops for a decision before an operation with effects.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Approvals {
    /// Runs routine effects. A model checks the others, and the host asks when it has a concern.
    Auto,
    /// Runs every effect without a check.
    Full,
    /// Asks before every effect. Also the reading of a server that predates the setting.
    #[default]
    Ask,
}

/// The folder a space works in, or none.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Folder {
    pub directory: Option<std::path::PathBuf>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Profile {
    #[serde(default)]
    pub approvals: Approvals,
    pub server_id: Uuid,
    pub generation: Uuid,
    pub main_space_id: i64,
    pub features: Vec<String>,
    pub account: AccountState,
    pub model: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PersonalSpace {
    pub request_id: Uuid,
    pub name: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Turn {
    pub request_id: Uuid,
    pub text: String,
    pub reply_to: Option<Uuid>,
    pub attention: Option<Attention>,
}

impl Turn {
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            request_id: Uuid::new_v4(),
            text: text.into(),
            reply_to: None,
            attention: None,
        }
    }

    pub fn valid(&self) -> bool {
        self.text.len() <= MAX_TURN
            && !self.text.trim().is_empty()
            && !self
                .text
                .chars()
                .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Receipt {
    pub request_id: Uuid,
    pub message_id: Uuid,
    pub run_id: RunId,
    pub attempt_id: Uuid,
}
