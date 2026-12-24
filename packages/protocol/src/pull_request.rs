//! The most recently updated pull request for the checked-out branch.
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum View {
    Unavailable(String),
    Missing { repository: String, branch: String },
    Found(Box<PullRequest>),
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct PullRequest {
    pub repository: String,
    pub number: u64,
    pub title: String,
    pub description: String,
    pub state: String,
    pub branch: String,
    pub base: String,
    pub author: Option<String>,
    pub files: u64,
    pub additions: u64,
    pub deletions: u64,
    pub checks: Vec<Check>,
    pub more_checks: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Check {
    pub name: String,
    pub status: Status,
    pub url: Option<String>,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Failed,
    Pending,
    Passed,
    Skipped,
}
