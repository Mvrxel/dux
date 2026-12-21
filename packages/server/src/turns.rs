use crate::{Fault, Host, Result};
use axum::{
    Json,
    extract::{Path, State, rejection::JsonRejection},
    http::{StatusCode, header},
    response::{IntoResponse, Response},
};
use dux_protocol::{Approvals, Folder, OpenSpace, PersonalSpace, Profile, Turn, turn::MAX_TURN};
use dux_protocol::{
    Space,
    approval::{Approval, Choice, ProjectLink, Recorded},
};
use serde::Deserialize;
use uuid::Uuid;

pub(crate) async fn pending(
    State(host): State<Host>,
    Path(space): Path<i64>,
) -> Result<Json<Vec<Approval>>> {
    host.engine
        .call(move |e| e.pending_approvals(space).map(Json))
        .await
}

pub(crate) async fn approval(
    State(host): State<Host>,
    Path(id): Path<Uuid>,
) -> Result<Json<Approval>> {
    host.engine.call(move |e| e.approval(id).map(Json)).await
}

pub(crate) async fn decide(
    State(host): State<Host>,
    Path(id): Path<Uuid>,
    Json(choice): Json<Choice>,
) -> Result<Json<Recorded>> {
    host.change(move |e| e.choose(id, choice)).await
}

pub(crate) async fn projects(
    State(host): State<Host>,
    Path(space): Path<i64>,
) -> Result<Json<Vec<Space>>> {
    host.engine.call(move |e| e.projects(space).map(Json)).await
}

pub(crate) async fn link(
    State(host): State<Host>,
    Path(space): Path<i64>,
    Json(input): Json<ProjectLink>,
) -> Result<Json<Vec<Space>>> {
    host.change(move |e| e.link_project(space, input)).await
}

use serde_json::json;

#[derive(Deserialize)]
#[serde(untagged)]
pub(crate) enum SpaceInput {
    Personal(PersonalSpace),
    Project(OpenSpace),
}

pub(crate) async fn profile(State(host): State<Host>) -> Result<Json<Profile>> {
    let account = host.provider.account().await?;
    host.engine
        .call(move |e| e.profile(account).map(Json))
        .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Model {
    model: String,
}

pub(crate) async fn model(State(host): State<Host>, Json(input): Json<Model>) -> Result<Json<()>> {
    host.change(move |engine| engine.select_model(input.model))
        .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Mode {
    approvals: Approvals,
}

pub(crate) async fn approvals(
    State(host): State<Host>,
    Json(input): Json<Mode>,
) -> Result<Json<()>> {
    host.change(move |engine| engine.set_approvals(input.approvals))
        .await
}

pub(crate) async fn folder(
    State(host): State<Host>,
    Path(space): Path<i64>,
    Json(input): Json<Folder>,
) -> Result<Json<Folder>> {
    let directory = match input.directory {
        Some(path) => Some(crate::routes::canonical(path).await?),
        None => None,
    };
    let text = match &directory {
        Some(path) => Some(
            path.to_str()
                .ok_or(Fault::Invalid("Invalid directory"))?
                .to_owned(),
        ),
        None => None,
    };
    host.change(move |engine| {
        engine.set_folder(space, text)?;
        Ok(Folder { directory })
    })
    .await
}

fn problem(status: StatusCode, code: &str, message: &str) -> Response {
    (status, Json(json!({"code":code,"message":message}))).into_response()
}

pub(crate) fn error(error: Fault) -> Response {
    match error {
        Fault::Conflict("setup_required") => problem(
            StatusCode::CONFLICT,
            "setup_required",
            "Sign in to ChatGPT and enable your plan to send messages.",
        ),
        Fault::Conflict("limit_reached") => problem(
            StatusCode::TOO_MANY_REQUESTS,
            "limit_reached",
            "Your model usage limit has been reached.",
        ),
        Fault::Invalid(message) => problem(StatusCode::BAD_REQUEST, "invalid_input", message),
        Fault::Conflict(message) => problem(StatusCode::CONFLICT, "conflict", message),
        Fault::Missing => problem(
            StatusCode::NOT_FOUND,
            "missing",
            "The requested space or message is unavailable.",
        ),
        Fault::Busy => (
            [(header::RETRY_AFTER, "1")],
            problem(
                StatusCode::SERVICE_UNAVAILABLE,
                "busy",
                "The queue is full. Try again shortly.",
            ),
        )
            .into_response(),
        other => other.into_response(),
    }
}

pub(crate) async fn admit(
    State(host): State<Host>,
    Path(space): Path<i64>,
    body: std::result::Result<Json<Turn>, JsonRejection>,
) -> Response {
    let input = match body {
        Ok(Json(input)) if input.text.len() <= MAX_TURN => input,
        Ok(_) => {
            return problem(
                StatusCode::PAYLOAD_TOO_LARGE,
                "too_large",
                "Messages can contain up to 16 KiB of text.",
            );
        }
        Err(e) if e.status() == StatusCode::PAYLOAD_TOO_LARGE => {
            return problem(e.status(), "too_large", "Request too large.");
        }
        Err(_) => return error(Fault::Invalid("Invalid message")),
    };
    let account = match host.provider.account().await {
        Ok(account) => account,
        Err(fault) => return error(fault),
    };
    match host
        .change(move |engine| engine.turn(space, input, account))
        .await
    {
        Ok(receipt) => (StatusCode::ACCEPTED, receipt).into_response(),
        Err(fault) => error(fault),
    }
}
