//! Keep ordinary chat and offline workflows available without a sandbox.
use serde_json::Value;
use std::{io, path::PathBuf};

fn unavailable() -> io::Error {
    io::Error::new(
        io::ErrorKind::Unsupported,
        "Code Mode needs a supported Linux sandbox",
    )
}

#[derive(Clone)]
pub(super) struct Workspace {
    pub root: PathBuf,
    pub home: PathBuf,
}

pub(super) struct Preview {
    pub detail: String,
    pub hash: Option<String>,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct Edit {
    #[serde(rename = "oldText")]
    _old: String,
    #[serde(rename = "newText")]
    _new: String,
    #[serde(default, rename = "replaceAll")]
    _all: bool,
}

pub(super) struct Regex;

pub(super) fn matcher(_: &str, _: bool) -> io::Result<Regex> {
    Err(unavailable())
}

impl Workspace {
    pub fn relative(&self, path: String) -> String {
        path
    }
    pub fn text(&self, _: &str) -> io::Result<String> {
        Err(unavailable())
    }
    pub fn read(&self, _: &str, _: Option<usize>, _: Option<usize>) -> io::Result<Value> {
        Err(unavailable())
    }
    pub fn list(&self, _: &str) -> io::Result<Value> {
        Err(unavailable())
    }
    pub fn working_directory(&self, _: &str) -> io::Result<PathBuf> {
        Err(unavailable())
    }
    pub fn preview_edit(&self, _: &str, _: &[Edit]) -> io::Result<Preview> {
        Err(unavailable())
    }
    pub fn preview_write(&self, _: &str, _: &str, _: Option<&str>) -> io::Result<Preview> {
        Err(unavailable())
    }
    pub fn edit(&self, _: &str, _: &[Edit], _: &str) -> io::Result<Value> {
        Err(unavailable())
    }
    pub fn replace(&self, _: &str, _: &str, _: &str) -> io::Result<Value> {
        Err(unavailable())
    }
    pub fn create(&self, _: &str, _: &str) -> io::Result<Value> {
        Err(unavailable())
    }
    pub fn publish(&self, _: &str, _: &str) -> io::Result<()> {
        Err(unavailable())
    }
    pub fn project_scripts(&self) -> io::Result<Vec<String>> {
        Err(unavailable())
    }
    pub fn find(&self, _: &str, _: &str, _: Option<&Regex>) -> io::Result<Value> {
        Err(unavailable())
    }
}

pub(crate) mod process {
    use super::*;
    use std::path::Path;
    pub(crate) async fn codex(_: &Path, _: &str) -> io::Result<String> {
        Err(unavailable())
    }
    pub(crate) async fn shell(_: &Path, _: &str, _: u64, _: usize) -> io::Result<Value> {
        Err(unavailable())
    }
}
