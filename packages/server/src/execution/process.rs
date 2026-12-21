mod output;

use output::Output;
use rustix::process::{Pid, Signal, kill_process_group};
use serde_json::{Value, json};
use std::{io, os::unix::process::ExitStatusExt, path::Path, process::Stdio, time::Duration};
use tokio::{
    io::AsyncReadExt,
    process::Command,
    time::{Instant, sleep_until},
};

const SETTLE: Duration = Duration::from_millis(250);
const AGENT_OUTPUT: usize = 64 * 1024;

struct Group(Pid);
impl Drop for Group {
    fn drop(&mut self) {
        if let Err(e) = kill_process_group(self.0, Signal::KILL)
            && e != rustix::io::Errno::SRCH
        {
            eprintln!("Could not stop command group: {e}");
        }
    }
}

/// Runs until the command exits. Background children that keep its pipes open are stopped shortly
/// after. A timeout returns what was printed, since the command may already have had effects.
async fn run(
    mut command: Command,
    directory: &Path,
    seconds: u64,
    limit: usize,
) -> io::Result<Value> {
    let mut child = command
        .current_dir(directory)
        .process_group(0)
        .kill_on_drop(true)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let id = child
        .id()
        .and_then(|n| i32::try_from(n).ok())
        .and_then(Pid::from_raw)
        .ok_or_else(|| io::Error::other("No child PID"))?;
    let _group = Group(id);
    let mut out = child
        .stdout
        .take()
        .ok_or_else(|| io::Error::other("No output pipe"))?;
    let mut err = child
        .stderr
        .take()
        .ok_or_else(|| io::Error::other("No error pipe"))?;
    let (mut stdout, mut stderr) = (Output::new(limit), Output::new(limit));
    let (mut out_open, mut err_open) = (true, true);
    let (mut out_buffer, mut err_buffer) = ([0; 8192], [0; 8192]);
    let mut status = None;
    let mut until = Instant::now() + Duration::from_secs(seconds);
    while status.is_none() || out_open || err_open {
        tokio::select! {
            count = out.read(&mut out_buffer), if out_open => {
                let bytes = out_buffer.get(..count?).unwrap_or_default();
                out_open = !bytes.is_empty();
                stdout.push(bytes);
            }
            count = err.read(&mut err_buffer), if err_open => {
                let bytes = err_buffer.get(..count?).unwrap_or_default();
                err_open = !bytes.is_empty();
                stderr.push(bytes);
            }
            exit = child.wait(), if status.is_none() => {
                status = Some(exit?);
                until = until.min(Instant::now() + SETTLE);
            }
            () = sleep_until(until) => break,
        }
    }
    let truncated = stdout.truncated() || stderr.truncated();
    Ok(json!({
        "stdout": stdout.text(),
        "stderr": stderr.text(),
        "code": status.and_then(|s| s.code()),
        "signal": status.and_then(|s| s.signal()),
        "timedOut": status.is_none(),
        "truncated": truncated,
    }))
}

/// Settings a command needs to find the user's tools. Anything else in the server's environment,
/// such as a provider key, stays out of reach of a command that prints its environment.
const ENVIRONMENT: &[&str] = &[
    "HOME", "USER", "LOGNAME", "LANG", "LC_ALL", "LC_CTYPE", "TZ", "TMPDIR",
];
const SYSTEM_PATH: &str = "/usr/local/bin:/usr/bin:/bin";

pub(super) async fn shell(
    directory: &Path,
    source: &str,
    seconds: u64,
    limit: usize,
) -> io::Result<Value> {
    let bash = Path::new("/bin/bash");
    let mut path = std::env::var_os("PATH").unwrap_or_default();
    if !path.is_empty() {
        path.push(":");
    }
    path.push(SYSTEM_PATH);
    let mut command = Command::new(if bash.exists() {
        bash
    } else {
        Path::new("/bin/sh")
    });
    command
        .env_clear()
        .envs(
            ENVIRONMENT
                .iter()
                .filter_map(|name| Some((name, std::env::var_os(name)?))),
        )
        .env("PATH", path)
        .env("TERM", "dumb")
        .env("NO_COLOR", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .args(["-c", source]);
    run(command, directory, seconds, limit).await
}

pub(crate) async fn codex(directory: &Path, prompt: &str) -> io::Result<String> {
    let mut command = Command::new("codex");
    command
        .env_remove("_DUX_INTERNAL_SERVER")
        .env_remove("DUX_HOME")
        .args([
            "exec",
            "--ephemeral",
            "--ignore-user-config",
            "--ignore-rules",
            "--sandbox",
            "read-only",
            "--skip-git-repo-check",
            "--",
            prompt,
        ]);
    let result = run(command, directory, 600, AGENT_OUTPUT).await?;
    if result.get("truncated") == Some(&Value::Bool(true)) {
        return Err(io::Error::other("Agent output too long"));
    }
    if result.get("code").and_then(Value::as_i64) != Some(0) {
        return Err(io::Error::other("Codex exited unsuccessfully"));
    }
    result
        .get("stdout")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| io::Error::other("No agent output"))
}
