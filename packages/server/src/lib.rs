mod chat;
mod chatgpt;
mod code;
mod engine;
mod project;

use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Path, RawQuery, Request, State},
    http::{StatusCode, header},
    middleware::{self, Next},
    response::{
        IntoResponse, Response,
        sse::{Event, KeepAlive, Sse},
    },
    routing::{get, post},
};
use dux_local::Endpoint;
use dux_protocol::{Decision, OpenSpace, Run, RunId, Space, SpaceSnapshot, Start, Status};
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
    agent: std::sync::Arc<dyn dux_agent::Agent>,
    code: std::sync::Arc<code::Runtime>,
    provider: std::sync::Arc<dyn chat::ModelProvider>,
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
            Self::Missing => (StatusCode::NOT_FOUND, "Space or run not found"),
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

impl Host {
    async fn change<T: Send + 'static>(
        &self,
        f: impl FnOnce(&mut Engine) -> Result<T> + Send + 'static,
    ) -> Result<Json<T>> {
        let changed = self.changed.clone();
        self.engine
            .call(move |engine| {
                let value = f(engine)?;
                changed.send_replace(());
                Ok(Json(value))
            })
            .await
    }
}

async fn start(State(host): State<Host>, Json(input): Json<Start>) -> Result<Json<Run>> {
    host.change(move |engine| engine.start(input)).await
}

async fn decide(
    State(host): State<Host>,
    Path(id): Path<RunId>,
    Json(input): Json<Decision>,
) -> Result<Json<Run>> {
    host.change(move |engine| engine.decide(id, input)).await
}

async fn open_space(
    State(host): State<Host>,
    Json(mut input): Json<OpenSpace>,
) -> Result<Json<Space>> {
    input = tokio::task::spawn_blocking(move || {
        if !input.directory.is_absolute() || !input.directory.is_dir() {
            return Err(Fault::Invalid("Supply an absolute project directory"));
        }
        input.directory = input
            .directory
            .canonicalize()
            .map_err(|e| Fault::Storage(e.into()))?;
        Ok(input)
    })
    .await
    .map_err(|e| Fault::Storage(e.into()))??;
    host.change(move |engine| engine.open_space(input)).await
}

async fn start_in(
    State(host): State<Host>,
    Path(space): Path<i64>,
    Json(input): Json<Start>,
) -> Result<Json<Run>> {
    host.change(move |engine| engine.start_in(Some(space), input))
        .await
}

fn focus(query: Option<String>) -> Result<Option<RunId>> {
    query
        .map(|q| {
            q.strip_prefix("focus=")
                .and_then(|v| v.parse().ok())
                .map(RunId)
                .ok_or(Fault::Invalid("Expected a run ID in focus"))
        })
        .transpose()
}

async fn space(
    State(host): State<Host>,
    Path(id): Path<i64>,
    RawQuery(query): RawQuery,
) -> Result<Json<SpaceSnapshot>> {
    let target = focus(query)?;
    host.engine
        .call(move |engine| engine.space(id, target).map(Json))
        .await
}

async fn space_events(
    State(host): State<Host>,
    Path(id): Path<i64>,
    RawQuery(query): RawQuery,
) -> Result<Response> {
    let target = focus(query)?;
    events(host, move |engine| engine.space(id, target)).await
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

async fn events<T>(
    host: Host,
    read: impl Fn(&mut Engine) -> Result<T> + Copy + Send + 'static,
) -> Result<Response>
where
    T: serde::Serialize + PartialEq + Send + 'static,
{
    let changed = host.changed.subscribe();
    let shutdown = host.shutdown.subscribe();
    let initial = host.engine.call(read).await?;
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
                let snapshot = host.engine.call(read).await.map_err(|error| {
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
        .keep_alive(KeepAlive::default().interval(Duration::from_millis(500)))
        .into_response())
}

fn routes(host: Host, token: Uuid, accounts: Router) -> Router {
    let expected = format!("Bearer {token}");
    Router::new()
        .route("/v1/health", get(|| async { "dux" }))
        .route("/v1/spaces", post(open_space))
        .route("/v1/spaces/{space}", get(space))
        .route("/v1/spaces/{space}/events", get(space_events))
        .route("/v1/spaces/{space}/skills", get(project::skills))
        .route("/v1/spaces/{space}/messages", post(chat::send))
        .route(
            "/v1/spaces/{space}/code",
            post(code::api::execute)
                .get(code::api::runs)
                .layer(DefaultBodyLimit::max(96 * 1024)),
        )
        .route("/v1/spaces/{space}/runs/{id}/calls", get(code::api::calls))
        .route(
            "/v1/spaces/{space}/scripts",
            get(code::api::scripts).post(code::api::save),
        )
        .route(
            "/v1/spaces/{space}/scripts/publish",
            post(code::api::publish),
        )
        .route(
            "/v1/spaces/{space}/schedules",
            get(code::api::schedules)
                .post(code::api::schedule)
                .layer(DefaultBodyLimit::max(32 * 1024)),
        )
        .route(
            "/v1/spaces/{space}/schedules/{id}/remove",
            post(code::api::unschedule),
        )
        .route("/v1/spaces/{space}/runs", post(start_in))
        .route("/v1/spaces/{space}/runs/{id}/steer", post(chat::steer))
        .route("/v1/spaces/{space}/runs/{id}/cancel", post(chat::cancel))
        .route("/v1/spaces/{space}/runs/{id}/resume", post(chat::resume))
        .route("/v1/runs", post(start))
        .route("/v1/runs/{id}", get(show))
        .route("/v1/runs/{id}/decision", post(decide))
        .route("/v1/runs/{id}/handoff", get(export))
        .route(
            "/v1/runs/{id}/events",
            get(|State(host), Path(id)| events(host, move |engine| engine.get(Some(id)))),
        )
        .route(
            "/v1/events",
            get(|State(host)| events(host, |engine| engine.get(None))),
        )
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
        code: std::sync::Arc::new(code::Runtime::new(home).await?),
        provider: std::sync::Arc::new(provider),
        agent: std::sync::Arc::new(dux_agent::Dux),
        engine: Worker(queue),
        changed,
        shutdown,
    };
    let scheduler = tokio::spawn(host.clone().schedule_loop());
    let router = routes(host, endpoint.token, accounts);
    endpoint.publish(home)?;
    axum::serve(listener, router)
        .with_graceful_shutdown(async move {
            if stopping.changed().await.is_err() {
                eprintln!("Server control channel closed");
            }
        })
        .await?;
    scheduler.await?;
    account_worker.await?;
    thread
        .join()
        .map_err(|panic| format!("Workflow worker stopped unexpectedly: {panic:?}"))?;
    std::fs::remove_file(home.join("server.json"))?;
    Ok(())
}
