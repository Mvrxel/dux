#![cfg(test)]

use std::{fs, path::Path, process::Command};

fn dux(root: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_dux"));
    command
        .current_dir(root)
        .env("DUX_HOME", root.join("profile"));
    command
}

#[test]
fn help_and_version_work_without_a_profile() {
    let root = tempfile::tempdir().expect("a temporary launch directory is required");
    let output = dux(root.path())
        .arg("--help")
        .output()
        .expect("help must run");
    assert!(output.status.success());
    let help = String::from_utf8(output.stdout).expect("help should be readable");
    assert!(help.contains("dux [OPTIONS] [directory]"));
    assert!(
        help.contains("--space <NAME>") && help.contains("--help") && help.contains("--version")
    );
    for command in ["login", "connect", "status", "models", "logout"] {
        assert!(help.contains(command), "{help}");
    }

    let version = dux(root.path())
        .arg("--version")
        .output()
        .expect("version must run");
    assert!(version.status.success());
    assert_eq!(
        String::from_utf8(version.stdout)
            .expect("version should be readable")
            .trim(),
        concat!("dux ", env!("CARGO_PKG_VERSION"))
    );
    assert!(!root.path().join("profile").exists());
}

#[test]
fn invalid_directories_and_extra_arguments_fail_before_startup() {
    let root = tempfile::tempdir().expect("a temporary launch directory is required");
    fs::write(root.path().join("file"), "").expect("a regular file is required");
    for path in ["missing", "file", "serve", "stop"] {
        let output = dux(root.path())
            .arg(path)
            .output()
            .expect("dux must launch");
        assert!(!output.status.success());
        assert!(
            String::from_utf8_lossy(&output.stderr)
                .contains(&format!("cannot open directory '{path}'"))
        );
    }
    for args in [
        &["watch", "1"][..],
        &[".", "."],
        &[".", "login"],
        &["--unknown"],
    ] {
        let output = dux(root.path())
            .args(args)
            .output()
            .expect("dux must launch");
        assert!(!output.status.success());
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("Usage: dux [OPTIONS] [directory]")
        );
    }
    assert!(!root.path().join("profile").exists());
}
