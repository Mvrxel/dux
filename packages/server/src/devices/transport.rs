use super::{Registry, Session, authorize};
use crate::Host;
use axum::{Extension, Router, middleware};
use dux_protocol::{
    AccountState,
    device::{Address, Server},
};
use hyper_util::{rt::TokioIo, service::TowerToHyperService};
use rustls::{
    RootCertStore, ServerConfig, pki_types::PrivatePkcs8KeyDer, server::WebPkiClientVerifier,
};
use serde::{Deserialize, Serialize};
use std::{fs, io::Write, net::Ipv4Addr, path::Path, sync::Arc, time::Duration};
use tokio::{
    net::{TcpListener, TcpStream},
    sync::{Semaphore, watch},
};
use tokio_rustls::TlsAcceptor;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

#[derive(Serialize, Deserialize)]
struct Identity {
    certificate: Vec<u8>,
    key: Vec<u8>,
}

impl Identity {
    fn load(home: &Path, generation: uuid::Uuid) -> Result<Self> {
        let path = home.join(format!("identity-{generation}.json"));
        if path.try_exists()? {
            return Ok(serde_json::from_slice(&fs::read(path)?)?);
        }
        let pair = rcgen::generate_simple_self_signed(vec!["127.0.0.1".into()])?;
        let identity = Self {
            certificate: pair.cert.der().to_vec(),
            key: pair.signing_key.serialize_der(),
        };
        let mut file = tempfile::NamedTempFile::new_in(home)?;
        file.write_all(&serde_json::to_vec(&identity)?)?;
        file.as_file().sync_all()?;
        file.persist_noclobber(path)?;
        Ok(identity)
    }

    fn acceptor(&self, registry: &Registry) -> Result<TlsAcceptor> {
        let mut roots = RootCertStore::empty();
        for entry in registry.devices.borrow().iter() {
            roots.add(entry.certificate.clone().into())?;
        }
        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let verifier =
            WebPkiClientVerifier::builder_with_provider(Arc::new(roots), provider.clone())
                .build()?;
        let config = ServerConfig::builder_with_provider(provider)
            .with_protocol_versions(&[&rustls::version::TLS13])?
            .with_client_cert_verifier(verifier)
            .with_single_cert(
                vec![self.certificate.clone().into()],
                PrivatePkcs8KeyDer::from(self.key.clone()).into(),
            )?;
        Ok(TlsAcceptor::from(Arc::new(config)))
    }
}

pub(crate) async fn start(home: &Path, host: Host, app: Router) -> Result<Router> {
    let (profile, devices) = host
        .engine
        .call(|e| Ok((e.profile(AccountState::SetupRequired)?, e.devices()?)))
        .await
        .map_err(|e| format!("Could not load paired devices: {e:?}"))?;
    let identity = Arc::new(Identity::load(home, profile.generation)?);
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
    let address = Address {
        port: listener.local_addr()?.port(),
        server: Server {
            server_id: profile.server_id,
            generation: profile.generation,
            certificate: identity.certificate.clone(),
        },
    };
    let registry = Registry {
        host,
        address,
        devices: watch::channel(devices).0,
    };
    let admin = registry.clone().admin();
    let mut shutdown = registry.host.shutdown.subscribe();
    tokio::spawn(async move {
        let slots = Arc::new(Semaphore::new(64));
        loop {
            let incoming = tokio::select! {
                _ = shutdown.changed() => break,
                incoming = listener.accept() => incoming,
            };
            let Ok((stream, _)) = incoming else { continue };
            let Ok(slot) = slots.clone().try_acquire_owned() else {
                continue;
            };
            let registry = registry.clone();
            let identity = identity.clone();
            let app = app.clone();
            tokio::spawn(async move {
                if let Err(error) = serve(stream, registry, identity, app, slot).await {
                    eprintln!("Device connection ended: {error}");
                }
            });
        }
    });
    Ok(admin)
}

async fn serve(
    stream: TcpStream,
    registry: Registry,
    identity: Arc<Identity>,
    app: Router,
    slot: tokio::sync::OwnedSemaphorePermit,
) -> Result<()> {
    stream.set_nodelay(true)?;
    let acceptor = identity.acceptor(&registry)?;
    let tls = tokio::time::timeout(Duration::from_secs(10), acceptor.accept(stream)).await??;
    let peer = tls
        .get_ref()
        .1
        .peer_certificates()
        .and_then(|certs| certs.first())
        .ok_or("Missing device certificate")?;
    let mut device = registry
        .devices
        .borrow()
        .iter()
        .find(|entry| entry.certificate == peer.as_ref())
        .map(|entry| entry.device.clone())
        .ok_or("Unknown device")?;
    if device.pending {
        let id = device.id;
        registry
            .update(move |e| e.activate(id))
            .await
            .map_err(|error| format!("Cannot activate device: {error:?}"))?;
        device.pending = false;
    }
    let session = Session {
        _slot: Arc::new(slot),
        device,
        host: registry.host.clone(),
        devices: registry.devices.subscribe(),
    };
    let mut stop = registry.host.shutdown.subscribe();
    let router = app
        .route_layer(middleware::from_fn(authorize))
        .layer(Extension(session.clone()));
    let service = TowerToHyperService::new(router);
    let connection = hyper::server::conn::http1::Builder::new()
        .serve_connection(TokioIo::new(tls), service)
        .with_upgrades();
    tokio::select! {
        result = connection => result?,
        _ = session.revoked() => {},
        _ = stop.wait_for(|done| *done) => {},
    }
    Ok(())
}
