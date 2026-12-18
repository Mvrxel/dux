use crate::Result;
use std::{
    env, fs,
    io::{BufRead, BufReader, Read, Write},
    net::{Ipv4Addr, TcpListener},
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::mpsc,
    thread,
    time::Duration,
};

fn valid(host: &str) -> bool {
    !host.is_empty()
        && host.len() <= 255
        && !host.starts_with('-')
        && host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".-_:+@".contains(&b))
}

pub fn hosts() -> Vec<String> {
    let Some(path) = env::var_os("HOME") else {
        return vec![];
    };
    let Ok(file) = fs::File::open(PathBuf::from(path).join(".ssh/config")) else {
        return vec![];
    };
    let mut hosts = Vec::new();
    for line in BufReader::new(file.take(256 * 1024))
        .lines()
        .map_while(std::result::Result::ok)
    {
        let mut words = line.split_whitespace();
        if words.next().is_some_and(|s| s.eq_ignore_ascii_case("host")) {
            for word in words
                .take_while(|w| !w.starts_with('#'))
                .filter(|w| valid(w))
            {
                if !hosts.iter().any(|h| h == word) {
                    hosts.push(word.to_owned());
                }
                if hosts.len() == 128 {
                    return hosts;
                }
            }
        }
    }
    hosts
}

fn ssh(host: &str) -> Result<Command> {
    if !valid(host) {
        return Err("Enter a saved SSH name or an address like user@server.".into());
    }
    let mut command = Command::new("ssh");
    command.args([
        "-T",
        "-a",
        "-x",
        "-oBatchMode=yes",
        "-oStrictHostKeyChecking=yes",
        "-oConnectTimeout=10",
        "-oConnectionAttempts=1",
        "-oServerAliveInterval=15",
        "-oServerAliveCountMax=3",
        "-oControlPath=none",
        "-oControlMaster=no",
        "-oPermitLocalCommand=no",
        "-oRemoteCommand=none",
        "-oExitOnForwardFailure=yes",
        "-oGatewayPorts=no",
    ]);
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    Ok(command)
}

struct Process(Child);

impl Drop for Process {
    fn drop(&mut self) {
        if let Err(e) = self.0.kill()
            && e.kind() != std::io::ErrorKind::InvalidInput
        {
            eprintln!("Could not stop SSH: {e}");
        }
        if let Err(e) = self.0.wait() {
            eprintln!("Could not wait for SSH: {e}");
        }
    }
}

fn failed(stderr: &str) -> crate::Error {
    if stderr.contains("HOST IDENTIFICATION HAS CHANGED")
        || stderr.contains("Host key verification failed")
        || stderr.contains("strict checking")
    {
        "We couldn’t verify this computer. Confirm its SSH fingerprint with the owner before connecting again.".into()
    } else if stderr.contains("Permission denied") {
        "SSH access was denied. Unlock the key for this computer and try again.".into()
    } else if stderr.contains("dux-missing") {
        "This computer needs dux. Install the dux CLI on the server first, then try again.".into()
    } else if stderr.contains("dux-service-needed") {
        super::InstallRequired.into()
    } else if stderr.contains("dux-install-failed") {
        "Couldn’t start the background service. Check that the server supports user services."
            .into()
    } else {
        "Couldn’t reach dux. Check the address and your connection, then try again.".into()
    }
}

fn start(mut command: Command, input: Option<&[u8]>) -> Result<(Process, String)> {
    let mut process = Process(
        command
            .spawn()
            .map_err(|e| format!("Couldn’t open SSH. {e}"))?,
    );
    let output = process.0.stdout.take().ok_or("Missing SSH output")?;
    let error = process.0.stderr.take().ok_or("Missing SSH errors")?;
    let errors = thread::spawn(move || {
        let mut detail = String::new();
        error.take(16384).read_to_string(&mut detail)?;
        Ok::<_, std::io::Error>(detail)
    });
    if let Some(data) = input {
        process
            .0
            .stdin
            .take()
            .ok_or("Missing SSH input")?
            .write_all(data)?;
    }
    let (send, receive) = mpsc::sync_channel(1);
    thread::spawn(move || {
        let mut line = String::new();
        let result = BufReader::new(output.take(32769))
            .read_line(&mut line)
            .map(|_| line);
        if send.send(result).is_err() {
            eprintln!("SSH response arrived after timeout");
        }
    });
    let line = receive
        .recv_timeout(Duration::from_secs(25))
        .map_err(|_timeout| "The connection timed out. Check your network and try again.")??;
    if line.is_empty() {
        drop(process);
        return Err(failed(
            &errors
                .join()
                .map_err(|_panic| "SSH stopped unexpectedly")??,
        ));
    }
    if line.len() > 32768 || !line.ends_with('\n') {
        return Err("The server returned an invalid response.".into());
    }
    Ok((process, line))
}

pub(super) fn helper<T: serde::de::DeserializeOwned>(
    host: &str,
    action: &str,
    input: &[u8],
) -> Result<T> {
    let mut command = ssh(host)?;
    command.args(["-oClearAllForwardings=yes", "--", host]).arg(format!(
        r#"export PATH="$HOME/.local/bin:$HOME/.cargo/bin:$PATH"; command -v dux >/dev/null || {{ echo dux-missing >&2; exit 1; }}; exec dux service {action}"#
    ));
    let (_process, line) = start(command, Some(input))?;
    serde_json::from_str(&line).map_err(|_json| "Update dux on the server and try again.".into())
}

pub(super) struct Tunnel {
    pub port: u16,
    _process: Process,
}

impl Tunnel {
    pub fn open(host: &str, remote: u16) -> Result<Self> {
        let port = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?
            .local_addr()?
            .port();
        let mut command = ssh(host)?;
        command
            .arg("-L")
            .arg(format!("127.0.0.1:{port}:127.0.0.1:{remote}"))
            .args(["--", host, "echo ready; exec cat >/dev/null"]);
        let (process, line) = start(command, None)?;
        if line.trim() != "ready" {
            return Err("Couldn’t open a private connection.".into());
        }
        Ok(Self {
            port,
            _process: process,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_ssh_destinations_are_accepted() {
        for host in [
            "-V",
            "example;id",
            "user@a b",
            "a\nb",
            "",
            "$(pwd)",
            "ssh://dev",
        ] {
            assert!(ssh(host).is_err());
        }
        for host in ["dev", "user@dev.example", "vm+name@vm.exe.xyz"] {
            assert!(ssh(host).is_ok());
        }
    }
}
