use crate::Result;
#[cfg(test)]
mod tests;
use aws_lc_rs::{
    aead::{AES_256_GCM, Aad, LessSafeKey, NONCE_LEN, Nonce, UnboundKey},
    rand::{SecureRandom, SystemRandom},
};
use dux_protocol::{Profile, Turn};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};
use uuid::Uuid;

#[derive(Serialize, Deserialize)]
pub(crate) struct Pending {
    pub space: i64,
    pub turn: Turn,
}

pub(crate) struct Outbox {
    root: PathBuf,
    key: LessSafeKey,
    identity: String,
}

pub(crate) fn random<const N: usize>() -> Result<[u8; N]> {
    let mut bytes = [0; N];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_crypto| "Could not obtain device randomness")?;
    Ok(bytes)
}

fn create(path: &Path, bytes: &[u8]) -> Result<bool> {
    let dir = path.parent().ok_or("Missing outbox directory")?;
    let mut temp = tempfile::NamedTempFile::new_in(dir)?;
    temp.write_all(bytes)?;
    temp.as_file().sync_all()?;
    match temp.persist_noclobber(path) {
        Ok(_) => {
            #[cfg(unix)]
            fs::File::open(dir)?.sync_all()?;
            Ok(true)
        }
        Err(e) if e.error.kind() == io::ErrorKind::AlreadyExists => Ok(false),
        Err(e) => Err(e.error.into()),
    }
}

impl Outbox {
    pub fn open(home: &Path, profile: &Profile) -> Result<Self> {
        let identity = format!("{}-{}", profile.server_id, profile.generation);
        let device = home.join("outbox.key");
        if !device.try_exists()? {
            create(&device, &random::<32>()?)?;
        }
        Self::encrypted(home, identity, &fs::read(device)?)
    }

    pub fn for_client(client: &crate::Client, profile: &Profile) -> Result<Self> {
        if let (Some(link), Some(pairing)) = (&client.link, client.target.pairing()) {
            let identity = format!(
                "{}-{}-{}",
                profile.server_id, profile.generation, pairing.device.id
            );
            return Self::encrypted(&client.home, identity, &link.outbox);
        }
        Self::open(&client.home, profile)
    }

    fn encrypted(home: &Path, identity: String, key: &[u8]) -> Result<Self> {
        let root = home.join("outbox").join(&identity);
        fs::create_dir_all(&root)?;
        let key = UnboundKey::new(&AES_256_GCM, key).map_err(|_crypto| "Invalid outbox key")?;
        Ok(Self {
            root,
            key: LessSafeKey::new(key),
            identity,
        })
    }

    fn path(&self, id: Uuid) -> PathBuf {
        self.root.join(id.to_string())
    }
    fn aad(&self, id: Uuid) -> Aad<String> {
        Aad::from(format!("{}-{id}", self.identity))
    }

    pub fn save(&self, space: i64, turn: &Turn) -> Result<()> {
        let id = turn.request_id;
        let mut data = serde_json::to_vec(&Pending {
            space,
            turn: turn.clone(),
        })?;
        let nonce = random::<NONCE_LEN>()?;
        self.key
            .seal_in_place_append_tag(Nonce::assume_unique_for_key(nonce), self.aad(id), &mut data)
            .map_err(|_crypto| "Could not protect this message")?;
        data.extend_from_slice(&nonce);
        if !create(&self.path(id), &data)? {
            let prior = self.read(id)?;
            if prior.space != space
                || prior.turn.text != turn.text
                || prior.turn.reply_to != turn.reply_to
            {
                return Err("A different message already uses this request ID".into());
            }
        }
        Ok(())
    }

    pub fn read(&self, id: Uuid) -> Result<Pending> {
        let mut data = fs::read(self.path(id))?;
        let end = data
            .len()
            .checked_sub(NONCE_LEN)
            .ok_or("Truncated outbox entry")?;
        let (body, nonce) = data.split_at_mut(end);
        let bytes = self
            .key
            .open_in_place(
                Nonce::assume_unique_for_key(nonce.try_into()?),
                self.aad(id),
                body,
            )
            .map_err(|_crypto| "Could not verify this saved message")?;
        Ok(serde_json::from_slice(bytes)?)
    }

    pub fn remove(&self, id: Uuid) -> Result<()> {
        match fs::remove_file(self.path(id)) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e.into()),
        }
    }

    pub fn pending(&self) -> Result<Vec<Uuid>> {
        let mut entries = Vec::new();
        for entry in fs::read_dir(&self.root)? {
            let file = entry?;
            if let Some(id) = file
                .file_name()
                .to_str()
                .and_then(|s| Uuid::parse_str(s).ok())
            {
                match file.metadata() {
                    Ok(meta) => entries.push((meta.modified()?, id)),
                    Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                    Err(e) => return Err(e.into()),
                }
            }
        }
        entries.sort();
        Ok(entries.into_iter().map(|(_, id)| id).collect())
    }
}
