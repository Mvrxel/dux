mod read;
mod socket;

use crate::{Fault, Host, Job, Result, Worker};
use axum::{
    Json, Router,
    extract::{Path, Query, State, WebSocketUpgrade},
    response::Response,
    routing::{get, post},
};
use dux_protocol::live::{Cursor, Frame, PROTOCOL, Page, View};
use rusqlite::{Connection, OpenFlags};
use serde::Deserialize;
use std::{sync::mpsc, thread};
use uuid::Uuid;

pub(super) fn reader(
    path: &std::path::Path,
) -> rusqlite::Result<(Worker<Connection>, thread::JoinHandle<()>)> {
    let mut db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let (tx, rx) = mpsc::sync_channel::<Job<Connection>>(64);
    let task = thread::spawn(move || {
        for job in rx {
            job(&mut db);
        }
    });
    Ok((Worker(tx), task))
}

pub(super) fn routes() -> Router<Host> {
    Router::new()
        .route("/v1/home", get(home))
        .route("/v1/live", get(live))
        .route("/v1/spaces/{space}/work", post(work))
        .route("/v1/spaces/{space}/timeline", get(history))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Selection {
    focus: i64,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct History {
    before: i64,
}

async fn home(State(host): State<Host>, Query(query): Query<Selection>) -> Result<Json<View>> {
    host.reader
        .call(move |db| {
            let (_, Frame::Snapshot(view)) = read::read(db, query.focus, None)? else {
                return Err(Fault::Missing);
            };
            Ok(Json(view))
        })
        .await
}

async fn history(
    State(host): State<Host>,
    Path(space): Path<i64>,
    Query(query): Query<History>,
) -> Result<Json<Page>> {
    if query.before <= 0 {
        return Err(Fault::Invalid("Invalid timeline position"));
    }
    host.reader
        .call(move |db| read::history(db, space, query.before).map(Json))
        .await
}

async fn work(
    State(host): State<Host>,
    Path(space): Path<i64>,
    Json(input): Json<dux_protocol::work::Read>,
) -> Result<axum::response::Response> {
    use axum::{http::header, response::IntoResponse};
    use flate2::{Compression, write::GzEncoder};
    host.reader
        .call(move |db| {
            let page = crate::engine::work::page(db, space, input)?;
            let mut writer = GzEncoder::new(Vec::new(), Compression::fast());
            serde_json::to_writer(&mut writer, &page)?;
            let body = writer.finish().map_err(|e| Fault::Storage(e.into()))?;
            Ok(([(header::CONTENT_TYPE, "application/gzip")], body).into_response())
        })
        .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Subscribe {
    focus: i64,
    epoch: Option<Uuid>,
    after: Option<i64>,
    #[serde(default)]
    gzip: bool,
    #[serde(default)]
    work: bool,
}

async fn live(
    State(host): State<Host>,
    Query(query): Query<Subscribe>,
    session: Option<axum::Extension<crate::devices::Session>>,
    ws: WebSocketUpgrade,
) -> Result<Response> {
    let ws = ws.protocols([PROTOCOL]);
    if ws.selected_protocol().is_none() {
        return Err(Fault::Invalid("Expected dux.live.v1"));
    }
    let cursor = match (query.epoch, query.after) {
        (Some(epoch), Some(seq)) if seq >= 0 => Some(Cursor { epoch, seq }),
        (None, None) => None,
        _ => return Err(Fault::Invalid("Supply both epoch and after")),
    };
    let mut shutdown = host.shutdown.subscribe();
    let mut feed = socket::Feed::new(&host, query.focus, query.gzip, query.work);
    let first = feed.read(cursor).await?;
    Ok(ws
        .read_buffer_size(4096)
        .write_buffer_size(0)
        .max_write_buffer_size(65536)
        .max_frame_size(512)
        .max_message_size(512)
        .on_upgrade(move |socket| async move {
            tokio::select! {
                _ = async {
                    match session {
                        Some(axum::Extension(device)) => device.revoked().await,
                        None => std::future::pending().await,
                    }
                } => {},
                _ = shutdown.wait_for(|done| *done) => {},
                result = feed.run(socket, first) => {
                    if let Err(Fault::Storage(error)) = result {
                        eprintln!("Live read failed: {error}");
                    }
                }
            }
        }))
}

#[cfg(test)]
mod tests;
