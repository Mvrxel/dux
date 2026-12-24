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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub robot: Option<u8>,
}

/// Creates a personal conversation with fixed user preferences. A folder can be attached later.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateRobot {
    pub request_id: Uuid,
    pub name: String,
    pub avatar: u8,
    pub instructions: String,
}

impl CreateRobot {
    /// Three chassis, each with eight colors.
    pub const AVATARS: u8 = 24;
    pub const MAX_INSTRUCTIONS: usize = 2048;

    pub fn valid(&self) -> bool {
        self.avatar < Self::AVATARS
            && !self.instructions.trim().is_empty()
            && self.instructions.len() <= Self::MAX_INSTRUCTIONS
            && !self.instructions.contains('\0')
    }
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
