pub mod approval;
pub mod automation;
pub use automation::{Automations, NeedsYou};
pub mod device;
pub mod live;
pub mod operation;
pub mod turn;
pub use turn::{AccountState, Approvals, Folder, PersonalSpace, Profile, Receipt, Turn};
pub mod files;
mod project;
pub mod pull_request;
pub use project::{CreateRobot, Listed, Listing, OpenProject, Repositories};
mod task;
pub mod work;
pub use task::*;
mod code;
pub use code::{Call, Execute, Notify, Operation, Program, Publish, Save, Schedule, Scheduled};
mod chat;
pub use chat::{Chat, Control, Message, Prompt, Role, SkillInfo, Usage};
use serde::{Deserialize, Serialize};
use std::fmt;
use uuid::Uuid;

/// The `Run::workflow` names the server gives to runs that a model or script drives.
pub mod workflow {
    pub const CHAT: &str = "chat";
    pub const SCRIPT: &str = "script";
    pub const AGENT: &str = "agent";
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(transparent)]
pub struct RunId(pub i64);

impl fmt::Display for RunId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Start {
    pub request_id: Uuid,
    pub task: String,
    pub workflow: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Decision {
    pub approval: Uuid,
    pub allow: bool,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Status {
    Generating,
    Completed,
    Failed,
    Interrupted,
    Cancelled,
    Queued,
    Drafted,
    Revising,
    Revised,
    AwaitingApproval { approval: Uuid },
    Approved,
    Rejected,
}

impl Status {
    pub fn can_steer(self) -> bool {
        matches!(
            self,
            Self::Generating
                | Self::Queued
                | Self::Drafted
                | Self::Revising
                | Self::Revised
                | Self::AwaitingApproval { .. }
        )
    }

    pub fn can_resume(self) -> bool {
        matches!(self, Self::Cancelled | Self::Interrupted | Self::Failed)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Generating => "Responding",
            Self::Completed => "Completed",
            Self::Failed => "Failed",
            Self::Cancelled => "Cancelled",
            Self::Interrupted => "Interrupted",
            Self::Queued => "Queued",
            Self::Drafted => "Drafted",
            Self::Revising => "Revising",
            Self::Revised => "Revised",
            Self::AwaitingApproval { .. } => "Awaiting approval",
            Self::Approved => "Approved",
            Self::Rejected => "Rejected",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Run {
    pub id: RunId,
    pub task: String,
    pub workflow: String,
    #[serde(flatten)]
    pub status: Status,
    pub history: Vec<String>,
    pub draft: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat: Option<Chat>,
}

#[derive(Serialize, Deserialize)]
pub struct Login {
    pub id: Uuid,
    pub url: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LoginRedirect {
    pub url: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Account {
    SignedOut,
    Connected {
        email: Option<String>,
        plan_enabled: bool,
    },
}

#[derive(Serialize, Deserialize)]
pub struct Logout {
    pub revocation_confirmed: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Model {
    pub slug: String,
    pub display_name: String,
}

impl fmt::Display for Account {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::SignedOut => f.write_str("Signed out of ChatGPT"),
            Self::Connected {
                email,
                plan_enabled,
            } => {
                f.write_str("Connected to ChatGPT")?;
                if let Some(email) = email {
                    write!(f, " as {email}")?;
                }
                if *plan_enabled {
                    f.write_str("\nUsing ChatGPT plan · https://chatgpt.com/settings/usage")
                } else {
                    f.write_str("\nPlan access disabled. Sign in again and allow dux to use your ChatGPT plan.")
                }
            }
        }
    }
}

impl fmt::Display for Logout {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.revocation_confirmed {
            f.write_str("Signed out of ChatGPT")
        } else {
            f.write_str("Signed out locally. Could not confirm revocation. Disconnect dux at https://chatgpt.com/settings/usage")
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OpenSpace {
    pub directory: std::path::PathBuf,
    pub name: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Space {
    pub id: i64,
    pub name: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Steer {
    pub request_id: Uuid,
    pub text: String,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ActivityKind {
    CodeStarted,
    Operation,
    CodeFinished,
    ScriptSaved,
    Delegated,
    Started,
    ContextLoaded,
    Superseded,
    Resumed,
    Generating,
    Completed,
    Failed,
    Interrupted,
    Cancelled,
    Steered,
    Drafted,
    RevisionRequested,
    Revised,
    ApprovalRequested,
    Approved,
    Rejected,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Activity {
    pub id: i64,
    pub at: String,
    pub kind: ActivityKind,
    pub actor: String,
    pub text: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Entry {
    pub run: Run,
    pub activity: Vec<Activity>,
}

pub const SPACE_PAGE: usize = 8;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct SpaceSnapshot {
    #[serde(default)]
    pub sequence: i64,
    #[serde(default)]
    pub messages: Vec<ChatPart>,
    #[serde(default)]
    pub tasks: Vec<Task>,
    pub space: Space,
    #[serde(default)]
    pub folder: Option<String>,
    #[serde(default)]
    pub needs_you: Vec<NeedsYou>,
    pub names: Vec<String>,
    /// The same spaces with their folders, so a client can group them by project.
    #[serde(default)]
    pub spaces: Vec<Listed>,
    pub entries: Vec<Entry>,
    pub focus: Option<RunId>,
    pub previous: Option<RunId>,
    pub next: Option<RunId>,
}
