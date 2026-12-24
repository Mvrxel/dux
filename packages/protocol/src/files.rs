//! Read-only previews for the folder attached to a Space.
use serde::{Deserialize, Serialize};

#[derive(Debug, Serialize, Deserialize, Default)]
pub struct Files {
    pub repository: bool,
    pub changes: Vec<Change>,
    pub documents: Vec<Document>,
    pub partial: bool,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Document {
    pub path: String,
    pub text: String,
    pub partial: bool,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Change {
    pub path: String,
    pub kind: Kind,
    pub added: usize,
    pub removed: usize,
    pub lines: Vec<Line>,
    pub partial: bool,
    pub binary: bool,
}

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Added,
    Deleted,
    Modified,
    Conflict,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Line {
    pub old: Option<u32>,
    pub new: Option<u32>,
    pub text: String,
}
