use serde::{Deserialize, Serialize};
use std::fs::{self, File, TryLockError};
use std::path::{Path, PathBuf};
use std::{env, io};
use uuid::Uuid;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

pub fn home() -> Result<PathBuf> {
    let path = match env::var_os("DUX_HOME") {
        Some(dir) => PathBuf::from(dir),
        None => {
            #[cfg(windows)]
            let state = PathBuf::from(env::var_os("LOCALAPPDATA").ok_or("Set DUX_HOME")?);
            #[cfg(not(windows))]
            let state = match env::var_os("XDG_STATE_HOME") {
                Some(dir) => PathBuf::from(dir),
                None => {
                    PathBuf::from(env::var_os("HOME").ok_or("Set DUX_HOME")?).join(".local/state")
                }
            };
            state.join("dux")
        }
    };
    if !path.is_absolute() {
        return Err("The dux state directory must be an absolute path".into());
    }
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.recursive(true).create(&path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let meta = path.symlink_metadata()?;
        if !meta.is_dir()
            || meta.mode() & 0o077 != 0
            || meta.uid() != rustix::process::geteuid().as_raw()
        {
            return Err("Use a private dux state directory owned by you with mode 0700".into());
        }
    }
    Ok(path)
}

pub fn lock(path: &Path) -> io::Result<File> {
    File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)
}

pub fn try_server_lock(home: &Path) -> io::Result<Option<File>> {
    let lease = lock(&home.join("server.lock"))?;
    match lease.try_lock() {
        Ok(()) => Ok(Some(lease)),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(error)) => Err(error),
    }
}

#[derive(Serialize, Deserialize)]
pub struct Endpoint {
    pub port: u16,
    pub token: Uuid,
}

impl Endpoint {
    pub fn publish(&self, home: &Path) -> Result<()> {
        let temp = home.join("server.tmp");
        fs::write(&temp, serde_json::to_vec(self)?)?;
        fs::rename(temp, home.join("server.json"))?;
        Ok(())
    }

    pub fn read(home: &Path) -> Result<Self> {
        Ok(serde_json::from_slice(&fs::read(
            home.join("server.json"),
        )?)?)
    }
}
