use std::{fs, path::PathBuf};

pub struct Fixture {
    pub _root: tempfile::TempDir,
    pub home: PathBuf,
    pub project: PathBuf,
}

impl Fixture {
    pub fn new() -> Self {
        let root = tempfile::tempdir().expect("a private test directory is required");
        let home = root.path().join("profile");
        let project = root.path().join("project");
        fs::create_dir(&project).expect("the project must exist outside DUX_HOME");
        Self {
            _root: root,
            home,
            project,
        }
    }
}
