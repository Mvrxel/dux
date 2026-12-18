use super::{Runner, fs::Workspace};
use crate::{Fault, Host, Result};
use axum::{
    Json,
    extract::{Path, State},
};
use dux_protocol::{Call, Execute, Publish, Run, RunId, Save, Schedule, Scheduled};

pub(super) async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> std::io::Result<T> + Send + 'static,
) -> Result<T> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| Fault::Storage(e.into()))?
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::AlreadyExists => Fault::Conflict("File already exists"),
            _ => Fault::Invalid("Cannot access this project file"),
        })
}

pub(crate) async fn execute(
    State(host): State<Host>,
    Path(space): Path<i64>,
    Json(request): Json<Execute>,
) -> Result<Json<Run>> {
    host.submit(move |engine| engine.execute(space, request, None))
        .await
}

pub(crate) async fn calls(
    State(host): State<Host>,
    Path((space, id)): Path<(i64, RunId)>,
) -> Result<Json<Vec<Call>>> {
    host.engine
        .call(move |e| e.calls(space, id))
        .await
        .map(Json)
}

pub(crate) async fn scripts(
    State(host): State<Host>,
    Path(space): Path<i64>,
) -> Result<Json<Vec<String>>> {
    host.list_scripts(space).await.map(Json)
}

impl Host {
    pub(super) async fn list_scripts(&self, space: i64) -> Result<Vec<String>> {
        let (root, mut items) = self
            .engine
            .call(move |e| Ok((e.directory(space)?, e.scripts(space)?)))
            .await?;
        let workspace = Workspace {
            root,
            home: self.code.home.clone(),
        };
        items.extend(blocking(move || workspace.project_scripts()).await?);
        Ok(items)
    }
}

pub(crate) async fn save(
    State(host): State<Host>,
    Path(space): Path<i64>,
    Json(request): Json<Save>,
) -> Result<Json<String>> {
    host.change(move |e| e.save_script(space, request)).await
}

pub(crate) async fn publish(
    State(host): State<Host>,
    Path(space): Path<i64>,
    Json(request): Json<Publish>,
) -> Result<Json<String>> {
    let (name, _) = request
        .script
        .rsplit_once('@')
        .ok_or(Fault::Invalid("Specify name@version"))?;
    let name = name.to_owned();
    let (root, text) = host
        .engine
        .call(move |e| Ok((e.directory(space)?, e.source(space, &request.script)?)))
        .await?;
    let workspace = Workspace {
        root,
        home: host.code.home.clone(),
    };
    blocking(move || {
        workspace.publish(&name, &text)?;
        Ok(Json(format!("project:{name}")))
    })
    .await
}

pub(crate) async fn schedule(
    State(host): State<Host>,
    Path(space): Path<i64>,
    Json(request): Json<Schedule>,
) -> Result<Json<Scheduled>> {
    host.change(move |e| e.schedule(space, request)).await
}

pub(crate) async fn schedules(
    State(host): State<Host>,
    Path(space): Path<i64>,
) -> Result<Json<Vec<Scheduled>>> {
    host.engine
        .call(move |e| e.schedules(space))
        .await
        .map(Json)
}

pub(crate) async fn unschedule(
    State(host): State<Host>,
    Path((space, id)): Path<(i64, i64)>,
) -> Result<Json<()>> {
    host.change(move |e| e.unschedule(space, id)).await
}

pub(crate) async fn runs(
    State(host): State<Host>,
    Path(space): Path<i64>,
) -> Result<Json<Vec<RunId>>> {
    host.engine
        .call(move |e| e.code_runs(space))
        .await
        .map(Json)
}

impl Runner<'_> {
    pub(super) async fn source(&self, reference: String) -> Result<String> {
        if let Some(name) = reference.strip_prefix("project:") {
            if !crate::project::valid_name(name) {
                return Err(Fault::Invalid("Invalid script name"));
            }
            let path = format!(".dux/scripts/{name}.js");
            let workspace = self.workspace.clone().ok_or(Fault::Missing)?;
            blocking(move || workspace.text(&path)).await
        } else {
            let space = self.scope.space;
            self.host
                .engine
                .call(move |e| e.source(space, &reference))
                .await
        }
    }
}
