mod transport;

use crate::{Host, Result, engine::devices::Registered};
use axum::{
    Extension, Json, Router,
    extract::{MatchedPath, Path, Request, State},
    http::{Method, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
    routing::{delete, get},
};
use dux_protocol::Approvals;
use dux_protocol::device::{Access, Address, Device, Enrollment, Invitation};
use tokio::sync::watch;
use uuid::Uuid;

pub(super) use transport::start;

#[derive(Clone)]
struct Registry {
    host: Host,
    address: Address,
    devices: watch::Sender<Vec<Registered>>,
}

impl Registry {
    fn admin(self) -> Router {
        Router::new()
            .route(
                "/v1/devices/address",
                get(|State(r): State<Self>| async move { Json(r.address) }),
            )
            .route("/v1/devices", get(list).post(invite))
            .route("/v1/devices/{id}", delete(revoke))
            .with_state(self)
    }

    async fn update<T: Send + 'static>(
        &self,
        change: impl FnOnce(&mut crate::Engine) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let devices = self.devices.clone();
        self.host
            .engine
            .call(move |engine| {
                let value = change(engine)?;
                devices.send_replace(engine.devices()?);
                Ok(value)
            })
            .await
    }
}

async fn list(State(r): State<Registry>) -> Result<Json<Vec<Device>>> {
    r.host
        .engine
        .call(|e| Ok(Json(e.devices()?.into_iter().map(|d| d.device).collect())))
        .await
}

async fn invite(
    State(r): State<Registry>,
    Json(input): Json<Enrollment>,
) -> Result<Json<Invitation>> {
    let device = r.update(move |e| e.invite(input)).await?;
    Ok(Json(Invitation {
        device,
        address: r.address,
    }))
}

async fn revoke(State(r): State<Registry>, Path(id): Path<Uuid>) -> Result<StatusCode> {
    r.update(move |e| e.revoke(id)).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Clone)]
pub(super) struct Session {
    _slot: std::sync::Arc<tokio::sync::OwnedSemaphorePermit>,
    device: Device,
    host: Host,
    devices: watch::Receiver<Vec<Registered>>,
}

impl Session {
    fn active(&self) -> bool {
        self.devices
            .borrow()
            .iter()
            .any(|d| d.device.id == self.device.id && !d.device.pending)
    }

    pub(super) async fn revoked(mut self) {
        while self.active() {
            if self.devices.changed().await.is_err() {
                break;
            }
        }
    }
}

async fn authorize(
    Extension(session): Extension<Session>,
    path: MatchedPath,
    request: Request,
    next: Next,
) -> Response {
    if !session.active() {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    // Outside Ask mode a request can run commands, so it needs the access that approves them.
    if session.device.access == Access::Work && starts_work(request.method(), &path, &request) {
        match session.host.engine.call(|e| e.approvals_mode()).await {
            Ok(Approvals::Ask) => (),
            Ok(Approvals::Auto | Approvals::Full) => {
                return (
                    StatusCode::FORBIDDEN,
                    "In this mode dux can act without asking. Pair this device with approval access, or switch dux to Ask.",
                )
                    .into_response();
            }
            Err(error) => return error.into_response(),
        }
    }
    if !permitted(session.device.access, request.method(), path.as_str()) {
        return (
            StatusCode::FORBIDDEN,
            "This device does not have permission. Check access on your dux server.",
        )
            .into_response();
    }
    next.run(request).await
}

fn starts_work(method: &Method, path: &MatchedPath, request: &Request) -> bool {
    method == Method::POST
        && match path.as_str() {
            "/v1/spaces/{space}/turns"
            | "/v1/spaces/{space}/runs/{id}/resume"
            | "/v1/spaces/{space}/runs/{id}/steer" => true,
            "/v1/spaces/{space}/tasks/{id}/{action}" => !request.uri().path().ends_with("/cancel"),
            _ => false,
        }
}

fn permitted(access: Access, method: &Method, route: &str) -> bool {
    match (method, route) {
        (
            &Method::GET,
            "/v1/health"
            | "/v1/profile"
            | "/v1/home"
            | "/v1/live"
            | "/v1/chatgpt/status"
            | "/v1/chatgpt/models"
            | "/v1/approvals/{id}"
            | "/v1/runs/{id}"
            | "/v1/runs/{id}/handoff"
            | "/v1/runs/{id}/events"
            | "/v1/events"
            | "/v1/spaces/{space}"
            | "/v1/spaces/{space}/runs/{id}"
            | "/v1/spaces/{space}/events"
            | "/v1/spaces/{space}/timeline"
            | "/v1/spaces/{space}/approvals"
            | "/v1/spaces/{space}/projects"
            | "/v1/spaces/{space}/tasks"
            | "/v1/spaces/{space}/tasks/{id}"
            | "/v1/spaces/{space}/tasks/{id}/history"
            | "/v1/spaces/{space}/tasks/{id}/events"
            | "/v1/spaces/{space}/search"
            | "/v1/spaces/{space}/topics"
            | "/v1/spaces/{space}/topics/{id}"
            | "/v1/spaces/{space}/automations"
            | "/v1/spaces/{space}/schedules",
        )
        | (&Method::POST, "/v1/spaces/{space}/work") => true,
        (&Method::POST, "/v1/approvals/{id}/decisions" | "/v1/runs/{id}/decision") => {
            access == Access::Approve
        }
        (
            &Method::POST,
            "/v1/spaces"
            | "/v1/spaces/{space}/turns"
            | "/v1/spaces/{space}/runs/{id}/cancel"
            | "/v1/spaces/{space}/runs/{id}/resume"
            | "/v1/spaces/{space}/runs/{id}/steer"
            | "/v1/spaces/{space}/tasks/{id}/{action}",
        )
        | (&Method::PUT, "/v1/profile/model") => access != Access::Read,
        (&Method::PUT, "/v1/profile/approvals" | "/v1/spaces/{space}/folder")
        | (
            &Method::GET,
            "/v1/folders"
            | "/v1/repositories"
            | "/v1/spaces/{space}/files"
            | "/v1/spaces/{space}/pull-request",
        )
        | (&Method::POST, "/v1/projects" | "/v1/spaces/{space}/projects" | "/v1/robots") => {
            access == Access::Approve
        }
        _ => false,
    }
}

#[test]
fn paired_project_tools_require_approval_access() {
    for (method, path) in [
        (Method::GET, "/v1/spaces/{space}/files"),
        (Method::GET, "/v1/spaces/{space}/pull-request"),
        (Method::POST, "/v1/robots"),
    ] {
        assert!(permitted(Access::Approve, &method, path));
        assert!(!permitted(Access::Work, &method, path));
        assert!(!permitted(Access::Read, &method, path));
    }
}
