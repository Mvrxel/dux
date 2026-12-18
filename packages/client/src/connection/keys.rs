use crate::Result;
use std::path::Path;
use uuid::Uuid;

#[cfg(target_os = "macos")]
pub fn save(_: &Path, id: Uuid, bytes: &[u8]) -> Result<()> {
    security_framework::passwords::set_generic_password("dux.device", &id.to_string(), bytes)?;
    Ok(())
}

#[cfg(target_os = "macos")]
pub fn load(_: &Path, id: Uuid) -> Result<Vec<u8>> {
    Ok(security_framework::passwords::get_generic_password(
        "dux.device",
        &id.to_string(),
    )?)
}

#[cfg(not(target_os = "macos"))]
pub fn save(home: &Path, id: Uuid, bytes: &[u8]) -> Result<()> {
    use std::io::Write;
    let mut file = tempfile::NamedTempFile::new_in(home)?;
    file.write_all(bytes)?;
    file.as_file().sync_all()?;
    file.persist_noclobber(home.join(format!("{id}.key")))?;
    Ok(())
}

#[cfg(not(target_os = "macos"))]
pub fn load(home: &Path, id: Uuid) -> Result<Vec<u8>> {
    Ok(std::fs::read(home.join(format!("{id}.key")))?)
}

#[derive(serde::Serialize, serde::Deserialize)]
pub(super) struct Secrets {
    pub private: String,
    pub outbox: [u8; 32],
}
