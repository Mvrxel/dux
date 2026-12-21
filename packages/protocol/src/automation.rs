//! What a Space can do again by itself, and what waits for the user.
//!
//! The server describes every feature with the same few fields, so an interface can show a new
//! kind of automation without knowing what it is.
use crate::{RunId, Space};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Automations {
    pub sections: Vec<Section>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Section {
    /// Stable name of the feature. An interface may pick an icon by it.
    pub key: String,
    pub title: String,
    pub items: Vec<Item>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Item {
    pub key: String,
    pub title: String,
    /// One quiet line in the user's words.
    pub detail: String,
    /// How the latest use ended, or that one is going on.
    #[serde(default)]
    pub last: Option<Outcome>,
    /// When the latest use started, in Unix seconds on the server.
    #[serde(default)]
    pub at: Option<i64>,
    /// The latest task, to open its steps.
    #[serde(default)]
    pub task: Option<i64>,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Running,
    Passed,
    Failed,
    Stopped,
}

/// Work in any Space that cannot go on without the user.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct NeedsYou {
    pub space: Space,
    pub title: String,
    pub detail: String,
    #[serde(default)]
    pub task: Option<i64>,
    #[serde(default)]
    pub run: Option<RunId>,
}

/// `release-checks@2` becomes `Release checks`.
pub fn title(reference: &str) -> String {
    let name = reference
        .rsplit_once('@')
        .map_or(reference, |(name, _)| name);
    let name = name.strip_prefix("project:").unwrap_or(name);
    let mut words = name.replace(['-', '_', '.'], " ");
    if let Some(first) = words.get_mut(..1) {
        first.make_ascii_uppercase();
    }
    words
}
