//! Projects group personal spaces by the folder they work in.
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use uuid::Uuid;

/// A space as a client lists it. Spaces with the same folder belong to one project.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Listed {
    pub id: i64,
    pub name: String,
    pub folder: Option<String>,
}

/// Adds a space to the project in `directory`. Without a name, returns the
/// project's first space and creates one if the folder is new to dux.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OpenProject {
    pub request_id: Uuid,
    pub directory: PathBuf,
    pub name: Option<String>,
}

/// The folders inside one folder on the server.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Listing {
    pub directory: String,
    pub folders: Vec<String>,
    /// Some folders were left out to keep the reply small.
    pub partial: bool,
}

/// Full paths of the git repositories the server's account used last, newest first.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Repositories {
    pub folders: Vec<String>,
}
