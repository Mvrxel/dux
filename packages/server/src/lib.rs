mod chatgpt;
mod engine;

use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Path, Request, State},
    http::{StatusCode, header},
    middleware::{self, Next},
    response::{
        IntoResponse, Response,
        sse::{Event, KeepAlive, Sse},
    },
    routing::{get, post},
};
use dux_local::Endpoint;
use dux_protocol::{Decision, Run, RunId, Start, Status};
use engine::{Engine, Fault};
use futures_util::{StreamExt, stream};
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
    engine: Worker<Engine>,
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

impl IntoResponse for Fault {
    fn into_response(self) -> Response {
        match self {
            Self::Missing => (StatusCode::NOT_FOUND, "Run not found"),
            Self::Invalid(message) => (StatusCode::BAD_REQUEST, message),
            Self::Conflict(message) => (StatusCode::CONFLICT, message),
            Self::Busy => (StatusCode::SERVICE_UNAVAILABLE, "Server busy"),
            Self::Provider(message) => (StatusCode::BAD_GATEWAY, message),
            Self::Storage(error) => {
                eprintln!("Storage error: {error}");
                (StatusCode::INTERNAL_SERVER_ERROR, "Storage error")
            }
        }
        .into_response()
    }
}

async fn start(State(host): State<Host>, Json(input): Json<Start>) -> Result<Json<Run>> {
    let changed = host.changed.clone();
    host.engine
        .call(move |engine| {
            let run = engine.start(input)?;
            changed.send_replace(());
            Ok(Json(run))
        })
        .await
}

async fn decide(
    State(host): State<Host>,
    Path(id): Path<RunId>,
    Json(input): Json<Decision>,
) -> Result<Json<Run>> {
    let changed = host.changed.clone();
    host.engine
        .call(move |engine| {
            let run = engine.decide(id, input)?;
            changed.send_replace(());
            Ok(Json(run))
        })
        .await
}

async fn show(State(host): State<Host>, Path(id): Path<RunId>) -> Result<Json<Run>> {
    Ok(Json(host.snapshot(Some(id)).await?.ok_or(Fault::Missing)?))
}

async fn export(State(host): State<Host>, Path(id): Path<RunId>) -> Result<String> {
    let run = host.snapshot(Some(id)).await?.ok_or(Fault::Missing)?;
    if run.status != Status::Approved {
        return Err(Fault::Conflict("Export requires an approved handoff"));
    }
    Ok(run.draft)
}

async fn events(host: Host, id: Option<RunId>) -> Result<Response> {
    let changed = host.changed.subscribe();
    let shutdown = host.shutdown.subscribe();
    let initial = host.snapshot(id).await?;
    let first = Event::default()
        .json_data(&initial)
        .map_err(|error| Fault::Storage(error.into()))?;
    let updates = stream::try_unfold(
        (host, changed, shutdown, initial),
        move |(host, mut changed, mut shutdown, current)| async move {
            loop {
                tokio::select! {
                    _ = shutdown.wait_for(|stopping| *stopping) => return Ok(None),
                    _ = changed.changed() => {}
                }
                let snapshot = host.snapshot(id).await.map_err(|error| {
                    std::io::Error::other(format!("Cannot refresh snapshot: {error:?}"))
                })?;
                if snapshot != current {
                    let event = Event::default()
                        .json_data(&snapshot)
                        .map_err(std::io::Error::other)?;
                    return Ok(Some((event, (host, changed, shutdown, snapshot))));
                }
            }
        },
    );
    let stream = stream::once(async move { Ok::<_, std::io::Error>(first) }).chain(updates);
    Ok(Sse::new(stream)
        .keep_alive(KeepAlive::default().interval(Duration::from_secs(3)))
        .into_response())
}

fn routes(host: Host, token: Uuid, accounts: Router) -> Router {
    let expected = format!("Bearer {token}");
    Router::new()
        .route("/v1/health", get(|| async { "dux" }))
        .route("/v1/runs", post(start))
        .route("/v1/runs/{id}", get(show))
        .route("/v1/runs/{id}/decision", post(decide))
        .route("/v1/runs/{id}/handoff", get(export))
        .route(
            "/v1/runs/{id}/events",
            get(|State(host), Path(id)| events(host, Some(id))),
        )
        .route("/v1/events", get(|State(host)| events(host, None)))
        .route(
            "/v1/stop",
            post(|State(host): State<Host>| async move {
                host.shutdown.send_replace(true);
                StatusCode::NO_CONTENT
            }),
        )
        .with_state(host)
        .merge(accounts)
        .layer(DefaultBodyLimit::max(4096))
        .layer(middleware::from_fn(move |request: Request, next: Next| {
            let authorized = request
                .headers()
                .get(header::AUTHORIZATION)
                .is_some_and(|value| value.as_bytes() == expected.as_bytes());
            async move {
                if authorized {
                    next.run(request).await
                } else {
                    StatusCode::UNAUTHORIZED.into_response()
                }
            }
        }))
}

#[tokio::main(flavor = "current_thread")]
pub async fn serve(
    home: &std::path::Path,
) -> std::result::Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let lock = dux_local::lock(&home.join("server.lock"))?;
    lock.try_lock()
        .map_err(|error| format!("Cannot claim server lock: {error}"))?;
    let engine = Engine::open(Connection::open(home.join("dux.db"))?)?;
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
    let (accounts, account_worker) = chatgpt::routes(home);
    let router = routes(
        Host {
            engine: Worker(queue),
            changed,
            shutdown,
        },
        endpoint.token,
        accounts,
    );
    endpoint.publish(home)?;
    axum::serve(listener, router)
        .with_graceful_shutdown(async move {
            if stopping.changed().await.is_err() {
                eprintln!("Server control channel closed");
            }
        })
        .await?;
    account_worker.await?;
    thread
        .join()
        .map_err(|panic| format!("Workflow worker stopped unexpectedly: {panic:?}"))?;
    std::fs::remove_file(home.join("server.json"))?;
    Ok(())
}
