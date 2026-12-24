mod chatgpt;
mod connectors;
mod devices;
mod engine;
mod execution;
mod files;
mod folders;
mod generation;
mod live;
mod orchestration;
mod project;
mod pull_request;
mod routes;
mod turns;

use dux_local::Endpoint;
use dux_protocol::{Run, RunId};
use engine::{Engine, Fault};
use rusqlite::Connection;
use std::{
    net::Ipv4Addr,
    sync::mpsc::{self, RecvTimeoutError},
    time::{Duration, Instant},
};
use tokio::sync::{oneshot, watch};
use uuid::Uuid;

type Result<T> = std::result::Result<T, Fault>;
type Job<S> = Box<dyn FnOnce(&mut S) + Send>;

struct Worker<S>(mpsc::SyncSender<Job<S>>);

impl<S> Clone for Worker<S> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

#[derive(Clone)]
struct Host {
    pulls: std::sync::Arc<pull_request::Cache>,
    model_slots: std::sync::Arc<tokio::sync::Semaphore>,
    agent: std::sync::Arc<dyn dux_agent::Agent>,
    code: std::sync::Arc<execution::Runtime>,
    provider: std::sync::Arc<dyn generation::ModelProvider>,
    engine: Worker<Engine>,
    reader: Worker<Connection>,
    text: tokio::sync::broadcast::Sender<i64>,
    changed: watch::Sender<()>,
    shutdown: watch::Sender<bool>,
}

impl<S: 'static> Worker<S> {
    async fn call<T: Send + 'static>(
        &self,
        execute: impl FnOnce(&mut S) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let (send, receive) = oneshot::channel();
        self.0
            .try_send(Box::new(move |state| {
                if send.send(execute(state)).is_err() {
                    eprintln!("Client disconnected before receiving a reply");
                }
            }))
            .map_err(|error| match error {
                mpsc::TrySendError::Full(_) => Fault::Busy,
                mpsc::TrySendError::Disconnected(_) => {
                    Fault::Storage("Server worker disconnected".into())
                }
            })?;
        receive
            .await
            .map_err(|error| Fault::Storage(error.into()))?
    }
}

impl Host {
    async fn snapshot(&self, id: Option<RunId>) -> Result<Option<Run>> {
        self.engine.call(move |engine| engine.get(id)).await
    }
}

fn run_engine(mut engine: Engine, queue: mpsc::Receiver<Job<Engine>>, changed: watch::Sender<()>) {
    const STEP: Duration = Duration::from_secs(1);
    let mut next = Instant::now() + STEP;
    loop {
        if Instant::now() >= next {
            match engine.tick() {
                Ok(true) => changed.send_replace(()),
                Ok(false) => (),
                Err(error) => eprintln!("Could not advance workflows: {error:?}"),
            }
            next = Instant::now() + STEP;
        }
        match queue.recv_timeout(next.saturating_duration_since(Instant::now())) {
            Ok(job) => job(&mut engine),
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

#[tokio::main(flavor = "current_thread")]
pub async fn serve(
    home: &std::path::Path,
) -> std::result::Result<(), Box<dyn std::error::Error + Send + Sync>> {
    run_server(home, "https://api.openai.com/v1/responses".to_owned()).await
}

async fn run_server(
    home: &std::path::Path,
    url: String,
) -> std::result::Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let lock = dux_local::lock(&home.join("server.lock"))?;
    lock.try_lock()
        .map_err(|error| format!("Cannot claim server lock: {error}"))?;
    let engine = Engine::open(Connection::open(home.join("dux.db"))?)
        .map_err(|e| format!("Cannot open the local database: {e:?}"))?;
    let (reader, read_thread) = live::reader(&home.join("dux.db"))?;
    let connectors = connectors::Settings::load(home, &engine)?;
    let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
    let endpoint = Endpoint {
        port: listener.local_addr()?.port(),
        token: Uuid::new_v4(),
    };
    let (queue, receiver) = mpsc::sync_channel(64);
    let (changed, _) = watch::channel(());
    let (shutdown, mut stopping) = watch::channel(false);
    let worker = changed.clone();
    let thread = std::thread::spawn(move || run_engine(engine, receiver, worker));
    let (accounts, account_worker, provider) =
        chatgpt::routes(home, url).map_err(|e| format!("Cannot start model provider: {e:?}"))?;
    let host = Host {
        pulls: Default::default(),
        model_slots: std::sync::Arc::new(tokio::sync::Semaphore::new(
            dux_workflows::queue::STREAMS,
        )),
        code: std::sync::Arc::new(execution::Runtime::new(home).await?),
        provider: std::sync::Arc::new(provider),
        agent: std::sync::Arc::new(dux_agent::Dux),
        engine: Worker(queue),
        reader,
        text: tokio::sync::broadcast::channel(128).0,
        changed,
        shutdown,
    };
    let webhook = if let Some(settings) = connectors {
        Some(settings.serve(host.clone()).await?)
    } else {
        None
    };
    let deliveries = tokio::spawn(host.clone().watch(Host::deliver));
    let coordinator = tokio::spawn(host.clone().watch(Host::coordinate));
    let scheduler = tokio::spawn(host.clone().watch(Host::start_due));
    let app = routes::routes(host.clone(), accounts);
    let admin = devices::start(
        home,
        host,
        app.clone()
            .layer(axum::extract::DefaultBodyLimit::max(4096)),
    )
    .await?;
    let router = routes::local(app.merge(admin), endpoint.token);
    endpoint.publish(home)?;
    axum::serve(listener, router)
        .with_graceful_shutdown(async move {
            if stopping.changed().await.is_err() {
                eprintln!("Server control channel closed");
            }
        })
        .await?;
    if let Some(webhook) = webhook {
        webhook.await??;
    }
    deliveries.await?;
    coordinator.await?;
    scheduler.await?;
    account_worker.await?;
    thread
        .join()
        .map_err(|panic| format!("Workflow worker stopped unexpectedly: {panic:?}"))?;
    tokio::task::spawn_blocking(move || read_thread.join())
        .await?
        .map_err(|panic| format!("Live reader stopped unexpectedly: {panic:?}"))?;
    std::fs::remove_file(home.join("server.json"))?;
    Ok(())
}
