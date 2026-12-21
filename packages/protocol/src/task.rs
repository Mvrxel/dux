use crate::{Message, Role, RunId, Status};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Attention {
    pub message_id: Option<Uuid>,
    pub seen_through: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Delivery {
    pub plugin: String,
    pub mode: String,
    pub target_run_id: RunId,
    pub expected_attempt_id: Uuid,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ChatPart {
    #[serde(flatten)]
    pub message: Message,
    pub group_id: Uuid,
    pub task_ids: Vec<i64>,
    pub topic_ids: Vec<i64>,
    /// The message this one answers, which can be older than the page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quote: Option<Quote>,
}

/// The start of a message that another one answers.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Quote {
    pub role: Role,
    pub text: String,
}

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq, Clone)]
pub struct Topic {
    pub id: i64,
    pub title: String,
    pub brief: String,
    pub sources: Vec<Uuid>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchHit {
    pub message_id: Uuid,
    pub excerpt: String,
    pub topics: Vec<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskState {
    Active,
    Waiting,
    Blocked,
    Completed,
    Failed,
    Cancelled,
}

impl TaskState {
    pub fn terminal(self) -> bool {
        matches!(self, Self::Completed | Self::Failed | Self::Cancelled)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Notification {
    #[default]
    Auto,
    Always,
    Never,
    OnFailure,
}

/// A helper inside a task, with what it last did.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Helper {
    pub run_id: RunId,
    pub parent: Option<RunId>,
    pub goal: String,
    #[serde(flatten)]
    pub status: Status,
    /// The label of the most recent operation.
    pub operation: Option<String>,
    /// The first line of a finished answer.
    pub result: Option<String>,
    /// The newest activity ID. It changes whenever the helper does something.
    pub revision: Option<i64>,
    /// Unix seconds on the server.
    pub started_at: Option<i64>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Task {
    pub id: i64,
    pub revision: i64,
    pub origin: Uuid,
    pub goal: String,
    pub state: TaskState,
    pub notify: Notification,
    pub topics: Vec<i64>,
    pub coordinator: Option<RunId>,
    pub workers: Vec<RunId>,
    #[serde(default)]
    pub helpers: Vec<Helper>,
    /// The coordinator's current turn, which can also do the work itself.
    #[serde(default)]
    pub lead: Option<Helper>,
    /// Unix seconds on the server.
    #[serde(default)]
    pub started_at: Option<i64>,
    pub remaining_turns: i64,
    pub workflow: Option<String>,
    pub steps: Vec<StepStatus>,
    /// Results from outside dux that this work waits for.
    #[serde(default)]
    pub waits: Vec<Wait>,
    pub summary: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub events: Vec<TaskEvent>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct StepStatus {
    pub id: String,
    pub state: String,
    pub run_id: Option<RunId>,
    /// The steps that finish before this one starts.
    #[serde(default)]
    pub needs: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Wait {
    pub title: String,
    pub detail: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct TaskEvent {
    pub id: Uuid,
    pub seq: i64,
    pub space_id: i64,
    pub task_id: i64,
    #[serde(rename = "type")]
    pub kind: String,
    pub source: String,
    pub run_id: Option<RunId>,
    pub attempt_id: Option<Uuid>,
    pub data: Value,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct HistoryPage {
    pub events: Vec<TaskEvent>,
    pub next_after: Option<i64>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskControl {
    pub request_id: Uuid,
    pub expected_revision: i64,
    pub text: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Definition {
    pub schema_version: u32,
    pub name: String,
    pub steps: Vec<Step>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Step {
    pub id: String,
    #[serde(default)]
    pub needs: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub script: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent: Option<AgentStep>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentStep {
    pub task: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub harness: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SaveWorkflow {
    pub request_id: Uuid,
    pub definition: Definition,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Launch {
    pub request_id: Uuid,
    #[serde(default)]
    pub input: Value,
    pub model: Option<String>,
    #[serde(default)]
    pub notify: Notification,
}
