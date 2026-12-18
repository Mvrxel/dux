use dux_codemode::{FRAME_LIMIT, Frame, Job, RESULT_LIMIT};
use serde_json::{Value, json};
use std::{io, process::Stdio, sync::Mutex, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStdin, ChildStdout, Command},
    time::timeout,
};

pub(super) struct Pool(Mutex<Option<Worker>>);

impl Pool {
    pub fn new() -> Self {
        Self(Mutex::new(None))
    }

    pub fn warm(&self) -> io::Result<()> {
        let child = Worker::spawn()?;
        let mut idle = self.0.lock().map_err(|e| io::Error::other(e.to_string()))?;
        idle.get_or_insert(child);
        Ok(())
    }

    pub fn take(&self) -> io::Result<Worker> {
        let ready = self
            .0
            .lock()
            .map_err(|e| io::Error::other(e.to_string()))?
            .take();
        if let Some(worker) = ready {
            if let Err(e) = self.warm() {
                eprintln!("Could not prewarm worker: {e}")
            }
            return Ok(worker);
        }
        Worker::spawn()
    }
}

pub(super) struct Worker {
    _child: Child,
    write: ChildStdin,
    read: BufReader<ChildStdout>,
}

impl Worker {
    fn spawn() -> io::Result<Self> {
        let mut command = Command::new(std::env::current_exe()?);
        #[cfg(not(test))]
        command.arg("--internal-code-worker");
        #[cfg(test)]
        command.args([
            "--exact",
            "execution::worker::worker_process",
            "--nocapture",
            "--ignored",
        ]);
        let mut child = command
            .env_clear()
            .current_dir("/")
            .kill_on_drop(true)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        Ok(Self {
            write: child
                .stdin
                .take()
                .ok_or_else(|| io::Error::other("Missing worker stdin"))?,
            read: BufReader::new(
                child
                    .stdout
                    .take()
                    .ok_or_else(|| io::Error::other("Missing worker stdout"))?,
            ),
            _child: child,
        })
    }

    async fn send(&mut self, mut data: Vec<u8>) -> io::Result<()> {
        data.push(b'\n');
        if data.len() > FRAME_LIMIT {
            return Err(io::Error::other("Worker message too large"));
        }
        timeout(Duration::from_secs(3), self.write.write_all(&data)).await?
    }

    pub async fn start(&mut self, job: Job) -> io::Result<()> {
        self.send(serde_json::to_vec(&job)?).await
    }

    pub async fn reply(&mut self, result: Result<Value, String>) -> io::Result<()> {
        let message = match result {
            Ok(value) => json!({"value":value}),
            Err(error) => json!({"error":error}),
        };
        self.send(serde_json::to_vec(&message)?).await
    }

    pub async fn next(&mut self) -> io::Result<Frame> {
        let mut bytes = Vec::new();
        timeout(Duration::from_secs(3), async {
            loop {
                (&mut self.read)
                    .take(131_073)
                    .read_until(b'\n', &mut bytes)
                    .await?;
                if !bytes.ends_with(b"\n") || bytes.len() > 131_072 {
                    return Err(io::Error::other(
                        "Worker stopped or exceeded the message limit",
                    ));
                }
                if cfg!(test) && !bytes.starts_with(b"{") {
                    bytes.clear();
                    continue;
                }
                let frame: Frame = serde_json::from_slice(&bytes)?;
                if !matches!(frame, Frame::Call { .. }) && bytes.len() > RESULT_LIMIT + 64 {
                    return Err(io::Error::other("Worker result too large"));
                }
                return Ok(frame);
            }
        })
        .await?
    }
}

#[cfg(test)]
#[test]
#[ignore = "spawned as a standalone sandbox by integration tests"]
fn worker_process() {
    dux_codemode::worker().expect("worker protocol");
}
