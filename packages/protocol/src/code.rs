use crate::RunId;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Program {
    Eval { source: String },
    Run { script: String },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Execute {
    pub request_id: Uuid,
    #[serde(flatten)]
    pub program: Program,
    #[serde(default = "empty")]
    pub input: Value,
}

fn empty() -> Value {
    serde_json::json!({})
}

impl Execute {
    pub fn new(program: Program, input: Value) -> Self {
        Self {
            request_id: Uuid::new_v4(),
            program,
            input,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Operation {
    pub name: String,
    pub state: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Call {
    pub message: Uuid,
    pub parent: Option<Uuid>,
    pub operations: Vec<Operation>,
    pub id: Uuid,
    pub run: RunId,
    pub attempt: Uuid,
    pub source: String,
    pub state: String,
    pub result: Option<Value>,
    pub elapsed_ms: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Save {
    pub name: String,
    pub from: Uuid,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Publish {
    pub script: String,
}

#[derive(Debug, Copy, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Notify {
    Never,
    #[default]
    OnFailure,
    OnChange,
    Always,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Schedule {
    pub request_id: Uuid,
    /// A saved script or a workflow. Exactly one is set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub script: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workflow: Option<String>,
    pub cron: String,
    #[serde(default = "utc")]
    pub timezone: String,
    #[serde(default)]
    pub notify: Notify,
    #[serde(default = "empty")]
    pub input: Value,
}

fn utc() -> String {
    "UTC".into()
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Scheduled {
    pub id: i64,
    pub schedule: Schedule,
    pub next_at: i64,
}
