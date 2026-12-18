use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Server {
    pub server_id: Uuid,
    pub generation: Uuid,
    pub certificate: Vec<u8>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Address {
    pub server: Server,
    pub port: u16,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Access {
    Read,
    Work,
    Approve,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Enrollment {
    pub name: String,
    pub certificate: Vec<u8>,
    pub access: Access,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Device {
    pub id: Uuid,
    pub name: String,
    pub access: Access,
    pub pending: bool,
}

#[derive(Serialize, Deserialize)]
pub struct Invitation {
    pub device: Device,
    pub address: Address,
}
