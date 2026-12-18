use crate::Result;
use dux_client::Client;
use std::{
    env,
    fs::File,
    path::Path,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

fn launch(home: &Path) -> Result<()> {
    let log = File::options()
        .create(true)
        .append(true)
        .open(home.join("server.log"))?;
    let mut command = Command::new(env::current_exe()?);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x00000008);
    }
    let mut child = command
        .env(crate::SERVER_ENV, "1")
        .current_dir(home)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(log)
        .spawn()?;
    thread::spawn(move || {
        if let Err(error) = child.wait() {
            eprintln!("Cannot wait for server: {error}");
        }
    });
    Ok(())
}

pub fn connect(home: &Path) -> Result<Client> {
    if dux_client::connection::paired(home)? {
        return Client::discover(home);
    }
    local(home)
}

pub fn local(home: &Path) -> Result<Client> {
    let startup = dux_local::lock(&home.join("startup.lock"))?;
    startup.lock()?;
    if let Some(lease) = dux_local::try_server_lock(home)? {
        let stale = home.join("server.json");
        if stale.try_exists()? {
            std::fs::remove_file(stale)?;
        }
        drop(lease);
        launch(home)?;
    }
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Ok(client) = Client::local(home)
            && client.health().is_ok()
        {
            return Ok(client);
        }
        if Instant::now() >= deadline {
            return Err(format!(
                "Server unavailable. See {}",
                home.join("server.log").display()
            )
            .into());
        }
        thread::sleep(Duration::from_millis(40));
    }
}
