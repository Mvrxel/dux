use crate::Result;
use dux_client::Client;
use std::{env, fs, io::Read, path::Path, process::Command, thread, time::Duration};

pub(super) fn run(home: &Path, action: &str) -> Result<()> {
    match action {
        "run" => return dux_server::serve(home),
        "install" => {
            install(home).map_err(|e| format!("dux-install-failed. {e}"))?;
            println!("true");
        }
        "pair" | "address" => {
            let client = Client::local(home).map_err(|e| format!("dux-service-needed. {e}"))?;
            let input = std::io::stdin().take(8192);
            if action == "pair" {
                let grant = client.invite(&serde_json::from_reader(input)?)?;
                println!("{}", serde_json::to_string(&grant)?);
            } else {
                let id: uuid::Uuid = serde_json::from_reader(input)?;
                let active = client.devices()?.iter().any(|d| d.id == id && !d.pending);
                println!("{}", serde_json::to_string(&(client.address()?, active))?);
            }
        }
        _ => return Err("Unknown service action".into()),
    }
    Ok(())
}

fn checked(program: &str, args: &[&str]) -> Result<()> {
    let output = Command::new(program).args(args).output()?;
    if !output.status.success() {
        return Err(format!(
            "{program} failed. {}",
            String::from_utf8_lossy(&output.stderr)
        )
        .into());
    }
    Ok(())
}

fn unit_path(path: &Path) -> Result<&str> {
    let path = path.to_str().ok_or("Use a UTF-8 service path.")?;
    if !path.starts_with('/')
        || path.contains(['%', '$', '\\', '"'])
        || path.chars().any(char::is_control)
    {
        return Err("Use a simple absolute path for the service.".into());
    }
    Ok(path)
}

fn install(home: &Path) -> Result<()> {
    if !cfg!(target_os = "linux") {
        return Err("Install the service on a Linux VM with systemd.".into());
    }
    let dir = env::var_os("XDG_CONFIG_HOME")
        .map(std::path::PathBuf::from)
        .unwrap_or(
            std::path::PathBuf::from(env::var_os("HOME").ok_or("Missing home")?).join(".config"),
        )
        .join("systemd/user");
    let file = dir.join("dux.service");
    let exe = env::current_exe()?;
    let unit = format!(
        "[Unit]\nDescription=Personal dux\n\n[Service]\nExecStart=\"{}\" service run\nEnvironment=\"DUX_HOME={}\"\nRestart=on-failure\nRestartSec=3\nUMask=0077\n\n[Install]\nWantedBy=default.target\n",
        unit_path(&exe)?,
        unit_path(home)?
    );
    fs::create_dir_all(dir)?;
    if file.try_exists()? {
        if fs::read_to_string(&file)? != unit {
            return Err(
                "A different dux service is already configured. Check it before continuing.".into(),
            );
        }
    } else {
        use std::io::Write;
        fs::File::create_new(&file)?.write_all(unit.as_bytes())?;
    }
    checked("systemctl", &["--user", "daemon-reload"])?;
    checked("loginctl", &["enable-linger"])?;
    if dux_local::try_server_lock(home)?.is_none() {
        checked("systemctl", &["--user", "enable", "dux.service"])?;
    } else {
        checked("systemctl", &["--user", "enable", "--now", "dux.service"])?;
    }
    for _ in 0..100 {
        if Client::local(home).and_then(|c| c.address()).is_ok() {
            return Ok(());
        }
        thread::sleep(Duration::from_millis(50));
    }
    Err("The service did not start. Check systemctl --user status dux.".into())
}
