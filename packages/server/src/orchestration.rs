use crate::{Fault, Host, Result, routes::events};
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Path, RawQuery, State},
    routing::{get, post},
};
use dux_protocol::{
    Automations, Definition, HistoryPage, Launch, SaveWorkflow, SearchHit, Task, TaskControl,
    Topic, automation,
};
use std::time::Duration;

pub(super) fn routes() -> Router<Host> {
    Router::new()
        .route("/capabilities", get(capabilities))
        .route("/automations", get(automations))
        .route("/tasks", get(tasks))
        .route("/tasks/{id}", get(task))
        .route(
            "/tasks/{id}/events",
            get(|State(h), Path((space, id))| events(h, Some(space), move |e| e.task(space, id))),
        )
        .route("/tasks/{id}/history", get(history))
        .route("/tasks/{id}/{action}", post(control))
        .route("/topics", get(topics))
        .route("/topics/{id}", get(topic))
        .route("/search", get(search))
        .route(
            "/workflows",
            get(workflows)
                .post(save)
                .layer(DefaultBodyLimit::max(32 * 1024)),
        )
        .route("/workflows/{reference}", get(workflow))
        .route(
            "/workflows/{reference}/runs",
            post(launch).layer(DefaultBodyLimit::max(16 * 1024)),
        )
}

async fn capabilities(
    State(host): State<Host>,
    Path(space): Path<i64>,
) -> Result<Json<serde_json::Value>> {
    host.engine.call(move |e| e.directory(space)).await?;
    Ok(Json(host.code.capabilities()))
}

async fn automations(
    State(host): State<Host>,
    Path(space): Path<i64>,
) -> Result<Json<Automations>> {
    let (mut found, folder, saved) = host
        .engine
        .call(move |e| {
            Ok((
                e.automations(space)?,
                e.current_folder(space)?,
                e.scripts(space)?,
            ))
        })
        .await?;
    let skills = if let Some(folder) = folder {
        tokio::task::spawn_blocking(move || crate::project::catalog(&folder))
            .await
            .map_err(|e| Fault::Storage(e.into()))??
    } else {
        Vec::new()
    };
    // Versions of one script count once.
    let scripts = saved
        .iter()
        .map(|reference| automation::title(reference))
        .collect::<std::collections::BTreeSet<_>>();
    let items = [
        (
            "scripts",
            "Scripts",
            scripts.into_iter().collect::<Vec<_>>(),
        ),
        (
            "skills",
            "Skills",
            skills.iter().map(|s| automation::title(&s.name)).collect(),
        ),
    ]
    .into_iter()
    .filter(|(.., names)| !names.is_empty())
    .map(|(key, title, names)| automation::Item {
        key: key.into(),
        title: title.into(),
        detail: names.join(", "),
        ..automation::Item::default()
    })
    .collect::<Vec<_>>();
    if !items.is_empty() {
        found.sections.push(automation::Section {
            key: "reusable".into(),
            title: "What dux can reuse".into(),
            items,
        });
    }
    Ok(Json(found))
}

async fn tasks(State(host): State<Host>, Path(space): Path<i64>) -> Result<Json<Vec<Task>>> {
    host.engine
        .call(move |e| e.task_list(space, true).map(Json))
        .await
}

async fn task(State(host): State<Host>, Path((space, id)): Path<(i64, i64)>) -> Result<Json<Task>> {
    host.engine.call(move |e| e.task(space, id).map(Json)).await
}

async fn history(
    State(host): State<Host>,
    Path((space, id)): Path<(i64, i64)>,
    RawQuery(q): RawQuery,
) -> Result<Json<HistoryPage>> {
    let after = q
        .map(|query| {
            query
                .strip_prefix("after=")
                .and_then(|v| v.parse().ok())
                .ok_or(Fault::Invalid("Invalid history cursor"))
        })
        .transpose()?
        .unwrap_or(0);
    host.engine
        .call(move |e| e.history(space, id, after).map(Json))
        .await
}

async fn control(
    State(host): State<Host>,
    Path((space, id, action)): Path<(i64, i64, String)>,
    Json(input): Json<TaskControl>,
) -> Result<Json<Task>> {
    host.change(move |e| e.task_control(space, id, &action, input))
        .await
}

async fn topics(State(host): State<Host>, Path(space): Path<i64>) -> Result<Json<Vec<Topic>>> {
    host.engine.call(move |e| e.topics(space).map(Json)).await
}

async fn topic(
    State(host): State<Host>,
    Path((space, id)): Path<(i64, i64)>,
) -> Result<Json<Topic>> {
    host.engine
        .call(move |e| e.topic(space, id).map(Json))
        .await
}

async fn search(
    State(host): State<Host>,
    Path(space): Path<i64>,
    RawQuery(q): RawQuery,
) -> Result<Json<Vec<SearchHit>>> {
    let text = form_urlencoded::parse(q.as_deref().unwrap_or("").as_bytes())
        .find(|(k, _)| k == "q")
        .ok_or(Fault::Invalid("Supply a query"))?
        .1
        .into_owned();
    host.engine
        .call(move |e| e.search(space, &text, None, 12).map(Json))
        .await
}

async fn workflows(State(host): State<Host>, Path(space): Path<i64>) -> Result<Json<Vec<String>>> {
    host.engine
        .call(move |e| e.workflows(space).map(Json))
        .await
}

async fn save(
    State(host): State<Host>,
    Path(space): Path<i64>,
    Json(save): Json<SaveWorkflow>,
) -> Result<Json<String>> {
    host.change(move |e| e.save_workflow(space, save)).await
}

async fn workflow(
    State(host): State<Host>,
    Path((space, name)): Path<(i64, String)>,
) -> Result<Json<Definition>> {
    host.engine
        .call(move |e| e.workflow(space, &name).map(Json))
        .await
}

async fn launch(
    State(host): State<Host>,
    Path((space, name)): Path<(i64, String)>,
    Json(input): Json<Launch>,
) -> Result<Json<Task>> {
    host.change(move |e| e.launch(space, name, input, None))
        .await
}

impl Host {
    pub(crate) async fn coordinate(self) {
        let mut stop = self.shutdown.subscribe();
        let mut updates = self.changed.subscribe();
        let mut interval = tokio::time::interval(Duration::from_secs(1));
        loop {
            tokio::select! {
                _=stop.wait_for(|done|*done)=>break,
                _=updates.changed()=>{},
                _=interval.tick()=>{},
            }
            for _ in 0..8 {
                let dispatch = self.dispatcher();
                let changed = self.changed.clone();
                let next = self
                    .engine
                    .call(move |e| {
                        if let Some(job) = e.ready()? {
                            dispatch(e, Some(job));
                            changed.send_replace(());
                            return Ok(true);
                        }
                        Ok(false)
                    })
                    .await;
                match next {
                    Ok(true) => (),
                    Ok(false) | Err(Fault::Busy) => break,
                    Err(error) => {
                        eprintln!("Cannot advance task: {error:?}");
                        break;
                    }
                }
            }
        }
    }
}

impl Host {
    pub(crate) async fn deliver(self) {
        let mut stop = self.shutdown.subscribe();
        let mut changes = self.changed.subscribe();
        let mut interval = tokio::time::interval(Duration::from_secs(1));
        loop {
            tokio::select! {
                _=stop.wait_for(|done|*done)=>break,
                _=changes.changed()=>{},
                _=interval.tick()=>{},
            }
            if let Err(error) = self.process_delivery().await
                && !matches!(error, Fault::Busy)
            {
                eprintln!("Delivery interrupted: {error:?}")
            }
        }
    }

    async fn process_delivery(&self) -> crate::Result<()> {
        let changed = self.changed.clone();
        let next = self
            .engine
            .call(move |e| {
                if e.expire_questions()? {
                    changed.send_replace(())
                }
                e.delivery()
            })
            .await?;
        if let Some(mut item) = next {
            let result = if let Some(source) = item.source.take() {
                self.code
                    .isolated(source, serde_json::json!({"event":item.event}), None)
                    .await
            } else {
                self.code.settled(&item.event).await
            };
            let decision = match result {
                Ok(value) => value,
                Err(error) => {
                    eprintln!("Hook failed: {error:?}");
                    serde_json::Value::Null
                }
            };
            let Json(()) = self.change(move |e| e.deliver(item, decision)).await?;
        }
        Ok(())
    }
}
