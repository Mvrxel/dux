use crate::{
    Host, Result,
    engine::{Engine, Fault},
    execution, generation, project,
};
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
use dux_protocol::{Decision, Run, RunId, Space, SpaceSnapshot, Start, Status};
use futures_util::{StreamExt, stream};
use std::time::Duration;
use uuid::Uuid;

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
    pub(crate) async fn change<T: Send + 'static>(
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

/// Resolves a folder on this machine to its canonical path.
pub(crate) async fn canonical(directory: std::path::PathBuf) -> Result<std::path::PathBuf> {
    tokio::task::spawn_blocking(move || {
        if !directory.is_absolute() || !directory.is_dir() {
            return Err(Fault::Invalid("Supply an absolute project directory"));
        }
        directory
            .canonicalize()
            .map_err(|e| Fault::Storage(e.into()))
    })
    .await
    .map_err(|e| Fault::Storage(e.into()))?
}

async fn entry(
    State(host): State<Host>,
    Path((space, id)): Path<(i64, RunId)>,
) -> Result<Json<dux_protocol::Entry>> {
    host.engine
        .call(move |e| e.entry(space, id).map(Json))
        .await
}

async fn create_robot(
    State(host): State<Host>,
    Json(input): Json<dux_protocol::CreateRobot>,
) -> Result<Json<Space>> {
    host.change(move |engine| engine.create_robot(input)).await
}

async fn open_space(
    State(host): State<Host>,
    Json(input): Json<crate::turns::SpaceInput>,
) -> Result<Json<Space>> {
    let mut input = match input {
        crate::turns::SpaceInput::Personal(value) => {
            return host.change(move |e| e.personal_space(value)).await;
        }
        crate::turns::SpaceInput::Project(value) => value,
    };
    input.directory = canonical(input.directory).await?;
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
    events(host, Some(id), move |engine| engine.space(id, target)).await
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

pub(super) async fn events<T>(
    host: Host,
    space: Option<i64>,
    read: impl Fn(&mut Engine) -> Result<T> + Copy + Send + 'static,
) -> Result<Response>
where
    T: serde::Serialize + PartialEq + Send + 'static,
{
    let changed = host.changed.subscribe();
    let text = host.text.subscribe();
    let shutdown = host.shutdown.subscribe();
    let initial = host.engine.call(read).await?;
    let first = Event::default()
        .json_data(&initial)
        .map_err(|error| Fault::Storage(error.into()))?;
    let updates = stream::try_unfold(
        (host, changed, text, shutdown, initial),
        move |(host, mut changed, mut text, mut shutdown, current)| async move {
            loop {
                tokio::select! {
                    _ = shutdown.wait_for(|stopping| *stopping) => return Ok(None),
                    _ = changed.changed() => {}
                    update = text.recv() => {
                        if let Ok(id) = update && space.is_some_and(|s| s != id) {
                            continue;
                        }
                    }
                }
                text = text.resubscribe();
                let snapshot = host.engine.call(read).await.map_err(|error| {
                    std::io::Error::other(format!("Cannot refresh snapshot: {error:?}"))
                })?;
                if snapshot != current {
                    let event = Event::default()
                        .json_data(&snapshot)
                        .map_err(std::io::Error::other)?;
                    return Ok(Some((event, (host, changed, text, shutdown, snapshot))));
                }
            }
        },
    );
    let stream = stream::once(async move { Ok::<_, std::io::Error>(first) }).chain(updates);
    Ok(Sse::new(stream)
        .keep_alive(KeepAlive::default().interval(Duration::from_millis(500)))
        .into_response())
}

pub(crate) fn routes(host: Host, accounts: Router) -> Router {
    Router::new()
        .merge(crate::live::routes())
        .nest("/v1/spaces/{space}", crate::orchestration::routes())
        .route("/v1/health", get(|| async { "dux" }))
        .route("/v1/spaces/{space}/approvals", get(crate::turns::pending))
        .route("/v1/approvals/{id}", get(crate::turns::approval))
        .route("/v1/approvals/{id}/decisions", post(crate::turns::decide))
        .route(
            "/v1/spaces/{space}/projects",
            get(crate::turns::projects).post(crate::turns::link),
        )
        .route("/v1/profile", get(crate::turns::profile))
        .route("/v1/profile/model", axum::routing::put(crate::turns::model))
        .route(
            "/v1/profile/approvals",
            axum::routing::put(crate::turns::approvals),
        )
        .route(
            "/v1/spaces/{space}/folder",
            axum::routing::put(crate::turns::folder),
        )
        .route("/v1/spaces/{space}/runs/{id}", get(entry))
        .route(
            "/v1/spaces/{space}/turns",
            post(crate::turns::admit).layer(DefaultBodyLimit::max(128 * 1024)),
        )
        .route(
            "/v1/spaces/{space}/pull-request",
            get(crate::pull_request::view),
        )
        .route("/v1/folders", get(crate::folders::browse))
        .route("/v1/repositories", get(crate::folders::suggest))
        .route("/v1/projects", post(crate::folders::open))
        .route("/v1/spaces", post(open_space))
        .route("/v1/robots", post(create_robot))
        .route("/v1/spaces/{space}", get(space))
        .route("/v1/spaces/{space}/events", get(space_events))
        .route("/v1/spaces/{space}/skills", get(project::skills))
        .route("/v1/spaces/{space}/files", get(crate::files::inspect))
        .route("/v1/spaces/{space}/messages", post(generation::send))
        .route(
            "/v1/spaces/{space}/code",
            post(execution::api::execute)
                .get(execution::api::runs)
                .layer(DefaultBodyLimit::max(96 * 1024)),
        )
        .route(
            "/v1/spaces/{space}/runs/{id}/calls",
            get(execution::api::calls),
        )
        .route(
            "/v1/spaces/{space}/scripts",
            get(execution::api::scripts).post(execution::api::save),
        )
        .route(
            "/v1/spaces/{space}/scripts/publish",
            post(execution::api::publish),
        )
        .route(
            "/v1/spaces/{space}/schedules",
            get(execution::api::schedules)
                .post(execution::api::schedule)
                .layer(DefaultBodyLimit::max(32 * 1024)),
        )
        .route(
            "/v1/spaces/{space}/schedules/{id}/remove",
            post(execution::api::unschedule),
        )
        .route("/v1/spaces/{space}/runs", post(start_in))
        .route(
            "/v1/spaces/{space}/runs/{id}/steer",
            post(generation::steer),
        )
        .route(
            "/v1/spaces/{space}/runs/{id}/cancel",
            post(generation::cancel),
        )
        .route(
            "/v1/spaces/{space}/runs/{id}/resume",
            post(generation::resume),
        )
        .route("/v1/runs", post(start))
        .route("/v1/runs/{id}", get(show))
        .route("/v1/runs/{id}/decision", post(decide))
        .route("/v1/runs/{id}/handoff", get(export))
        .route(
            "/v1/runs/{id}/events",
            get(|State(host), Path(id)| events(host, None, move |engine| engine.get(Some(id)))),
        )
        .route(
            "/v1/events",
            get(|State(host)| events(host, None, |engine| engine.get(None))),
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
}

pub(crate) fn local(router: Router, token: Uuid) -> Router {
    let expected = format!("Bearer {token}");
    router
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
