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

impl Workspace {
    pub fn text(&self, _: &str) -> io::Result<String> {
        Err(unavailable())
    }
    pub fn read(&self, _: &str) -> io::Result<Value> {
        Err(unavailable())
    }
    pub fn replace(&self, _: &str, _: &str, _: &str) -> io::Result<Value> {
        Err(unavailable())
    }
    pub fn publish(&self, _: &str, _: &str) -> io::Result<()> {
        Err(unavailable())
    }
    pub fn project_scripts(&self) -> io::Result<Vec<String>> {
        Err(unavailable())
    }
    pub fn find(&self, _: &str, _: Option<&str>) -> io::Result<Value> {
        Err(unavailable())
    }
}

pub(crate) mod process {
    use super::*;
    use std::path::Path;
    pub(crate) async fn codex(_: &Path, _: &str) -> io::Result<String> {
        Err(unavailable())
    }
    pub(crate) async fn shell(_: &Path, _: &str, _: u64) -> io::Result<Value> {
        Err(unavailable())
    }
}
