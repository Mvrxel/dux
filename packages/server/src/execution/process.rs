use rustix::process::{Pid, Signal, kill_process_group};
use serde_json::{Value, json};
use std::{io, path::Path, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncRead, AsyncReadExt},
    process::Command,
    time::timeout,
};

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

async fn read(reader: impl AsyncRead + Unpin) -> io::Result<String> {
    let mut buffer = Vec::new();
    reader.take(8193).read_to_end(&mut buffer).await?;
    if buffer.len() > 8192 {
        return Err(io::Error::other("Command output exceeded 8 KiB"));
    }
    Ok(String::from_utf8_lossy(&buffer).into_owned())
}

async fn run(mut command: Command, directory: &Path, seconds: u64) -> io::Result<Value> {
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
    let out = child
        .stdout
        .take()
        .ok_or_else(|| io::Error::other("No output pipe"))?;
    let err = child
        .stderr
        .take()
        .ok_or_else(|| io::Error::other("No error pipe"))?;
    let (stdout, stderr, status) = timeout(Duration::from_secs(seconds), async {
        tokio::try_join!(read(out), read(err), child.wait())
    })
    .await??;
    Ok(json!({"stdout":stdout,"stderr":stderr,"code":status.code()}))
}

pub(super) async fn shell(directory: &Path, source: &str, seconds: u64) -> io::Result<Value> {
    let mut command = Command::new("/bin/sh");
    command
        .env_clear()
        .env("PATH", "/usr/local/bin:/usr/bin:/bin")
        .args(["-c", source]);
    run(command, directory, seconds).await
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
    let result = run(command, directory, 600).await?;
    if result.get("code").and_then(Value::as_i64) != Some(0) {
        return Err(io::Error::other("Codex exited unsuccessfully"));
    }
    result
        .get("stdout")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| io::Error::other("No agent output"))
}
