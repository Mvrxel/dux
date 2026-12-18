use super::{Pairing, keys, ssh};
use crate::Result;
use rustls::{ClientConfig, ClientConnection, RootCertStore, pki_types::PrivatePkcs8KeyDer};
use std::{net::Ipv4Addr, path::Path, sync::Arc, time::Duration};
use ureq::{
    Agent,
    tls::{Certificate, ClientCert, PrivateKey, TlsConfig},
};

pub(crate) struct Link {
    tunnel: ssh::Tunnel,
    pub agent: Agent,
    tls: Arc<ClientConfig>,
    pub profile: std::sync::OnceLock<dux_protocol::Profile>,
    pub outbox: [u8; 32],
}

impl Link {
    pub fn open(home: &Path, pairing: &Pairing, port: u16) -> Result<Self> {
        let secrets: keys::Secrets = serde_json::from_slice(&keys::load(home, pairing.key)?)?;
        let private = PrivateKey::from_pem(secrets.private.as_bytes())?;
        let certificate = &pairing.certificate;
        let server = &pairing.server.certificate;
        let mut roots = RootCertStore::empty();
        roots.add(server.clone().into())?;
        let tls = ClientConfig::builder_with_provider(Arc::new(
            rustls::crypto::aws_lc_rs::default_provider(),
        ))
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .with_root_certificates(roots)
        .with_client_auth_cert(
            vec![certificate.clone().into()],
            PrivatePkcs8KeyDer::from(private.der().to_vec()).into(),
        )?;
        let credential =
            ClientCert::new_with_certs(&[Certificate::from_der(certificate).to_owned()], private);
        let config = TlsConfig::builder()
            .client_cert(Some(credential))
            .root_certs([Certificate::from_der(server).to_owned()].into())
            .build();
        let agent = Agent::config_builder()
            .proxy(None)
            .max_redirects(0)
            .http_status_as_error(false)
            .tls_config(config)
            .timeout_connect(Some(Duration::from_secs(10)))
            .timeout_recv_response(Some(Duration::from_secs(10)))
            .timeout_per_read(Some(Duration::from_secs(15)))
            .build()
            .into();
        let tunnel = ssh::Tunnel::open(&pairing.host, port)?;
        Ok(Self {
            tunnel,
            agent,
            tls: Arc::new(tls),
            profile: std::sync::OnceLock::new(),
            outbox: secrets.outbox,
        })
    }

    pub fn port(&self) -> u16 {
        self.tunnel.port
    }

    pub fn socket(&self) -> Result<ClientConnection> {
        Ok(ClientConnection::new(
            self.tls.clone(),
            Ipv4Addr::LOCALHOST.into(),
        )?)
    }
}
