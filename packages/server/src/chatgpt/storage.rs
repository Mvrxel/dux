use super::{Accounts, Fault, Profile, Result, storage};
use std::{fs, io};
use uuid::Uuid;

impl Accounts {
    pub(super) fn read(&self) -> Result<Profile> {
        match fs::File::open(&self.file) {
            Ok(file) => serde_json::from_reader(file).map_err(|error| {
                if error.is_io() {
                    storage(error.into())
                } else {
                    Fault::Provider("Invalid ChatGPT profile.")
                }
            }),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Profile {
                host: Uuid::new_v4(),
                pending_client: None,
                registration: None,
            }),
            Err(e) => Err(storage(e)),
        }
    }

    pub(super) fn save(&self, profile: &Profile) -> Result<()> {
        let home = self
            .file
            .parent()
            .ok_or(Fault::Invalid("Invalid profile path"))?;
        let mut file = tempfile::NamedTempFile::new_in(home).map_err(storage)?;
        serde_json::to_writer(&mut file, profile)?;
        file.as_file().sync_all().map_err(storage)?;
        file.persist(&self.file).map_err(|e| storage(e.error))?;
        #[cfg(unix)]
        fs::File::open(home)
            .and_then(|dir| dir.sync_all())
            .map_err(storage)?;
        Ok(())
    }
}
