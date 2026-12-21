//! Private UI state complements the public conversation. The two positions
//! are independent: activity can advance without publishing a message.
use crate::{ChatPart, Entry, Listed, NeedsYou, RunId, Status, Task};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Default, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Read {
    pub focus: Option<RunId>,
    pub entries: Vec<(RunId, i64, Status)>,
    pub messages: Vec<(Uuid, usize)>,
    pub sequence: Option<i64>,
    pub tasks: Option<i64>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Page {
    pub revision: i64,
    pub previous: Option<RunId>,
    pub next: Option<RunId>,
    pub order: Vec<RunId>,
    pub entries: Vec<Entry>,
    pub sequence: i64,
    pub messages: Vec<ChatPart>,
    pub reuse: Vec<Uuid>,
    #[serde(default)]
    pub folder: Option<String>,
    #[serde(default)]
    pub needs_you: Vec<NeedsYou>,
    #[serde(default)]
    pub spaces: Vec<Listed>,
    pub tasks_revision: i64,
    pub tasks: Option<Vec<Task>>,
}
