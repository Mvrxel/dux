use super::{Engine, Fault, Result, parse_uuid};
use dux_protocol::device::{Device, Enrollment};
use rusqlite::params;
use uuid::Uuid;

#[derive(Clone)]
pub(crate) struct Registered {
    pub device: Device,
    pub certificate: Vec<u8>,
}

impl Engine {
    pub(crate) fn devices(&self) -> Result<Vec<Registered>> {
        let mut query = self.db.prepare(
            "SELECT id, name, access, certificate, expires IS NOT NULL FROM devices
             WHERE expires IS NULL OR expires > unixepoch() ORDER BY rowid",
        )?;
        let mut rows = query.query([])?;
        let mut result = Vec::new();
        while let Some(row) = rows.next()? {
            result.push(Registered {
                device: Device {
                    id: parse_uuid(&row.get::<_, String>(0)?)?,
                    name: row.get(1)?,
                    access: serde_json::from_str(&row.get::<_, String>(2)?)?,
                    pending: row.get(4)?,
                },
                certificate: row.get(3)?,
            });
        }
        Ok(result)
    }

    pub(crate) fn invite(&mut self, input: Enrollment) -> Result<Device> {
        let name = input.name.trim();
        if name.is_empty() || name.len() > 80 || name.chars().any(char::is_control) {
            return Err(Fault::Invalid("Choose a shorter device name."));
        }
        if input.certificate.len() > 1024
            || rustls::RootCertStore::empty()
                .add(input.certificate.as_slice().into())
                .is_err()
        {
            return Err(Fault::Invalid("Invalid device certificate."));
        }
        self.db
            .execute("DELETE FROM devices WHERE expires <= unixepoch()", [])?;
        let devices = self.devices()?;
        if devices.iter().any(|d| d.certificate == input.certificate) {
            return Err(Fault::Conflict("Device already registered."));
        }
        if devices.len() >= 32 {
            return Err(Fault::Conflict(
                "Remove an unused device before adding another.",
            ));
        }
        let id = Uuid::new_v4();
        self.db.execute(
            "INSERT INTO devices VALUES(?1,?2,?3,?4,unixepoch()+300)",
            params![
                id.to_string(),
                name,
                serde_json::to_string(&input.access)?,
                input.certificate
            ],
        )?;
        Ok(Device {
            id,
            name: name.into(),
            access: input.access,
            pending: true,
        })
    }

    pub(crate) fn activate(&mut self, id: Uuid) -> Result<()> {
        if self.db.execute(
            "UPDATE devices SET expires=NULL WHERE id=?1 AND (expires IS NULL OR expires>unixepoch())",
            [id.to_string()],
        )? == 0 {
            return Err(Fault::Missing);
        }
        Ok(())
    }

    pub(crate) fn revoke(&mut self, id: Uuid) -> Result<()> {
        if self
            .db
            .execute("DELETE FROM devices WHERE id=?1", [id.to_string()])?
            == 0
        {
            return Err(Fault::Missing);
        }
        Ok(())
    }
}
