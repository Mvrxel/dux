mod keys;
mod link;
mod ssh;

use crate::{Client, Result};
use dux_protocol::device::{Access, Address, Device, Enrollment, Invitation, Server};
pub(crate) use link::Link;
use serde::{Deserialize, Serialize};
pub use ssh::hosts;
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
use uuid::Uuid;

#[derive(Debug)]
pub struct InstallRequired;

impl std::fmt::Display for InstallRequired {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Start dux on this server to keep working when you close your laptop.")
    }
}
impl std::error::Error for InstallRequired {}

#[derive(Debug)]
pub struct Revoked;

impl std::fmt::Display for Revoked {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Access has been removed. Pair this device again to reconnect.")
    }
}
impl std::error::Error for Revoked {}

#[derive(Serialize, Deserialize, Clone)]
pub struct Pairing {
    pub host: String,
    pub device: Device,
    server: Server,
    key: Uuid,
    certificate: Vec<u8>,
    pub connected: bool,
}

pub fn device_defaults<'a>(saved: Option<&'a Pairing>, host: &str) -> (&'a str, Access) {
    if let Some(p) = saved.filter(|p| p.host == host) {
        return (&p.device.name, p.device.access);
    }
    let name = if cfg!(target_os = "macos") {
        "My Mac"
    } else {
        "My computer"
    };
    (name, Access::Approve)
}

/// What to type on this computer to sign in on a server. Account changes stay on the server,
/// so a paired window cannot make them.
pub fn login_command(host: &str) -> String {
    format!(
        r#"ssh -t {host} 'PATH="$HOME/.local/bin:$HOME/.cargo/bin:$PATH" dux login --no-browser'"#
    )
}

pub fn saved(home: &Path) -> Result<Option<Pairing>> {
    match fs::read(home.join("connection.json")) {
        Ok(data) => Ok(Some(serde_json::from_slice(&data)?)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

fn save(home: &Path, pairing: &Pairing) -> Result<()> {
    let mut file = tempfile::NamedTempFile::new_in(home)?;
    file.write_all(&serde_json::to_vec(pairing)?)?;
    file.as_file().sync_all()?;
    file.persist(home.join("connection.json"))?;
    #[cfg(unix)]
    fs::File::open(home)?.sync_all()?;
    Ok(())
}

pub fn paired(home: &Path) -> Result<bool> {
    Ok(saved(home)?.is_some_and(|s| s.connected))
}

pub fn disconnect(home: &Path) -> Result<()> {
    if let Some(mut pairing) = saved(home)? {
        pairing.connected = false;
        save(home, &pairing)?;
    }
    Ok(())
}

pub fn pair(home: &Path, host: &str, name: &str, access: Access, install: bool) -> Result<Client> {
    if install {
        ssh::helper::<bool>(host, "install", &[])?;
    }
    let identity = rcgen::generate_simple_self_signed(vec!["dux.device".to_owned()])?;
    let certificate = identity.cert.der().to_vec();
    let input = Enrollment {
        name: name.into(),
        access,
        certificate: certificate.clone(),
    };
    let invitation: Invitation = ssh::helper(host, "pair", &serde_json::to_vec(&input)?)?;
    let key = Uuid::new_v4();
    let secrets = keys::Secrets {
        private: identity.signing_key.serialize_pem(),
        outbox: crate::outbox::random()?,
    };
    keys::save(home, key, &serde_json::to_vec(&secrets)?)?;
    let mut pairing = Pairing {
        host: host.into(),
        key,
        device: invitation.device,
        server: invitation.address.server,
        certificate,
        connected: true,
    };
    pairing.device.pending = false;
    let client = Target::new(home, Some(pairing.clone())).open(Some(invitation.address.port))?;
    save(home, &pairing)?;
    Ok(client)
}

pub fn resume(home: &Path, mut pairing: Pairing, install: bool) -> Result<Client> {
    if install {
        ssh::helper::<bool>(&pairing.host, "install", &[])?;
    }
    if pairing.connected {
        return Target::new(home, Some(pairing)).open(None);
    }
    pairing.connected = true;
    let client = Target::new(home, Some(pairing.clone())).open(None)?;
    save(home, &pairing)?;
    Ok(client)
}

#[derive(Clone)]
pub struct Target {
    home: PathBuf,
    remote: Option<Arc<Remote>>,
}

struct Remote {
    pairing: Pairing,
    link: Mutex<Option<Arc<Link>>>,
}

impl Target {
    fn new(home: &Path, pairing: Option<Pairing>) -> Self {
        Self {
            home: home.to_owned(),
            remote: pairing.map(|pairing| {
                Arc::new(Remote {
                    pairing,
                    link: Mutex::new(None),
                })
            }),
        }
    }

    pub(crate) fn local(home: &Path) -> Self {
        Self::new(home, None)
    }

    pub(crate) fn discover(home: &Path) -> Result<Client> {
        Self::new(home, saved(home)?.filter(|s| s.connected)).open(None)
    }

    pub fn pairing(&self) -> Option<&Pairing> {
        self.remote.as_ref().map(|r| &r.pairing)
    }

    pub fn client(&self) -> Result<Client> {
        let Some(remote) = &self.remote else {
            return Client::local(&self.home);
        };
        let link = remote
            .link
            .lock()
            .map_err(|_poisoned| "Connection interrupted")?
            .clone();
        if let Some(link) = link {
            return Ok(self.client_for(link));
        }
        self.open(None)
    }

    pub(crate) fn reconnect(&self) -> Result<Client> {
        self.open(None)
    }

    fn open(&self, port: Option<u16>) -> Result<Client> {
        let Some(remote) = &self.remote else {
            return Client::local(&self.home);
        };
        let pairing = &remote.pairing;
        let port = if let Some(port) = port {
            port
        } else {
            let (address, active): (Address, bool) = ssh::helper(
                &pairing.host,
                "address",
                &serde_json::to_vec(&pairing.device.id)?,
            )?;
            if address.server != pairing.server {
                return Err("This address now leads to a different dux. Check the server before pairing again.".into());
            }
            if !active {
                return Err(Revoked.into());
            }
            address.port
        };
        let link = Arc::new(Link::open(&self.home, pairing, port)?);
        let client = self.client_for(link.clone());
        let profile = client.profile()?;
        if profile.server_id != pairing.server.server_id
            || profile.generation != pairing.server.generation
        {
            return Err("The conversation belongs to a different dux profile.".into());
        }
        link.profile
            .set(profile)
            .map_err(|_profile| "Duplicate server identity")?;
        *remote
            .link
            .lock()
            .map_err(|_poisoned| "Connection interrupted")? = Some(link);
        Ok(client)
    }

    fn client_for(&self, link: Arc<Link>) -> Client {
        Client {
            home: self.home.clone(),
            target: self.clone(),
            agent: link.agent.clone(),
            port: link.port(),
            token: None,
            link: Some(link),
        }
    }
}

impl Client {
    pub fn verified_profile(&self) -> Result<dux_protocol::Profile> {
        match self.link.as_ref().and_then(|link| link.profile.get()) {
            Some(profile) => Ok(profile.clone()),
            None => self.profile(),
        }
    }

    pub fn target(&self) -> Target {
        self.target.clone()
    }

    pub fn remote(&self) -> bool {
        self.link.is_some()
    }

    pub fn devices(&self) -> Result<Vec<Device>> {
        self.get_json("devices")
    }

    pub fn revoke(&self, id: Uuid) -> Result<()> {
        self.delete(&format!("devices/{id}"))?;
        Ok(())
    }

    pub fn invite(&self, enrollment: &Enrollment) -> Result<Invitation> {
        self.post_json("devices", enrollment)
    }

    pub fn address(&self) -> Result<Address> {
        self.get_json("devices/address")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn re_pairing_preserves_the_saved_access_and_device_name_for_that_host() {
        let saved = Pairing {
            host: "devbox".into(),
            device: Device {
                id: Uuid::new_v4(),
                name: "Family laptop".into(),
                access: Access::Read,
                pending: false,
            },
            server: Server {
                server_id: Uuid::new_v4(),
                generation: Uuid::new_v4(),
                certificate: vec![],
            },
            key: Uuid::new_v4(),
            certificate: vec![],
            connected: false,
        };
        assert_eq!(
            device_defaults(Some(&saved), "devbox"),
            ("Family laptop", Access::Read)
        );
        assert_eq!(
            device_defaults(Some(&saved), "other"),
            device_defaults(None, "other")
        );
    }
}
