use dux_local::Endpoint;
use std::{
    fs,
    path::Path,
    process::{Child, Command},
    thread,
    time::{Duration, Instant},
};

pub struct Process(pub Child);

impl Drop for Process {
    fn drop(&mut self) {
        if self
            .0
            .try_wait()
            .expect("inspect the private server")
            .is_none()
        {
            self.0.kill().expect("the private server must stop");
        }
        self.0.wait().expect("the private server must be reaped");
    }
}

pub fn launch(
    home: &Path,
    mut command: Command,
    timeout: Duration,
    poll: Duration,
) -> (Process, Endpoint) {
    let file = home.join("server.json");
    let previous = fs::read(&file).ok();
    let mut server = Process(
        command
            .env("DUX_HOME", home)
            .env("_DUX_INTERNAL_SERVER", "1")
            .spawn()
            .expect("private server must launch"),
    );
    let deadline = Instant::now() + timeout;
    loop {
        if let Ok(data) = fs::read(&file)
            && previous.as_ref() != Some(&data)
        {
            return (
                server,
                serde_json::from_slice(&data).expect("valid endpoint"),
            );
        }
        assert!(server.0.try_wait().expect("can inspect server").is_none());
        assert!(Instant::now() < deadline, "server did not start");
        thread::sleep(poll);
    }
}
