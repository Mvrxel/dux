use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "operation", deny_unknown_fields)]
pub enum StepRequest {
    #[serde(rename = "agent.spawn")]
    Helper {
        helper: String,
        task: String,
        sources: Vec<Uuid>,
    },
    #[serde(rename = "project.read")]
    Read {
        #[serde(rename = "projectId")]
        project_id: i64,
        path: String,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Approval {
    pub approval_id: Uuid,
    pub operation_id: Uuid,
    pub attempt_id: Uuid,
    pub revision: i64,
    pub origin_id: Uuid,
    pub run_id: crate::RunId,
    pub space_id: i64,
    pub target: String,
    pub scope: Vec<String>,
    pub action: String,
    pub expires_at: String,
    pub state: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Choice {
    pub request_id: Uuid,
    pub attempt_id: Uuid,
    pub expected_revision: i64,
    pub allow: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Recorded {
    pub request_id: Uuid,
    pub approval_id: Uuid,
    pub operation_id: Uuid,
    pub decision: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectLink {
    pub request_id: Uuid,
    pub project_id: i64,
    pub attached: bool,
}
