use super::{
    argument,
    catalog::{Handler, WorkspaceOp},
};
use crate::execution::{
    Output, Runner,
    fs::{Edit, matcher},
    message, plugins, process,
};
use crate::{
    Fault,
    engine::{
        chat::{Command, Part},
        code::Admission,
    },
    project,
};
use dux_codemode::Job;
use dux_protocol::{Prompt, RunId, Save, Schedule, Status, Steer};
use futures_util::future::BoxFuture;
use serde::Deserialize;
use serde_json::{Value, json};
use std::time::Duration;
use uuid::Uuid;

/// How long a request for a helper waits for a free slot.
const SPAWN_WAIT: Duration = Duration::from_secs(120);

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Patch {
    expected_hash: String,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Write {
    expected_hash: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct Page {
    offset: Option<usize>,
    limit: Option<usize>,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct Glob {
    #[serde(default)]
    path: String,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct Search {
    glob: Option<String>,
    #[serde(default)]
    path: String,
    #[serde(default)]
    regex: bool,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Shell {
    timeout: Option<u64>,
    #[serde(default)]
    cwd: String,
    max_bytes: Option<usize>,
}

/// Both streams of a default command fit in the result of one call.
const SHELL_OUTPUT: usize = 7 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Spawn {
    #[serde(default)]
    peers: Vec<RunId>,
    task: String,
    harness: Option<String>,
    model: Option<String>,
    input: Option<Value>,
}

fn options<T: serde::de::DeserializeOwned + Default>(
    args: &[Value],
    index: usize,
) -> Result<T, String> {
    if args.len() <= index {
        Ok(T::default())
    } else {
        argument(args, index)
    }
}

async fn file<T: Send + 'static>(
    f: impl FnOnce() -> std::io::Result<T> + Send + 'static,
) -> Result<T, String> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

impl Runner<'_> {
    pub(super) fn invoke<'a>(
        &'a mut self,
        id: Uuid,
        name: &'a str,
        args: &'a [Value],
        depth: u8,
        handler: Option<Handler>,
    ) -> BoxFuture<'a, Output> {
        Box::pin(async move {
            let Some(handler) = handler else {
                return self.plugin(id, name, args, depth).await;
            };
            let scope = self.scope;
            let host = self.host;
            let space = scope.space;
            match handler {
                Handler::Workspace(op) => self.workspace_operation(op, args).await,
                Handler::ScriptsList => host
                    .list_scripts(space)
                    .await
                    .map(|s| json!(s))
                    .map_err(message),
                Handler::ScriptsSave => {
                    let save: Save = argument(args, 0)?;
                    host.change(move |e| {
                        e.active(scope)?;
                        e.save_script(space, save)
                    })
                    .await
                    .map(|s| json!(s.0))
                    .map_err(message)
                }
                Handler::ScriptsRun => {
                    let code = self.source(argument(args, 0)?).await.map_err(message)?;
                    self.call(
                        code,
                        args.get(1).cloned().unwrap_or_else(|| json!({})),
                        None,
                        Some(id),
                        depth + 1,
                    )
                    .await
                    .map_err(message)?
                    .1
                }
                Handler::SchedulesCreate => {
                    let mut spec: Value = argument(args, 0)?;
                    spec.as_object_mut()
                        .ok_or("Expected schedule options")?
                        .insert("request_id".into(), json!(Uuid::new_v4()));
                    let spec: Schedule = serde_json::from_value(spec).map_err(|e| e.to_string())?;
                    host.change(move |e| {
                        e.active(scope)?;
                        e.schedule(space, spec)
                    })
                    .await
                    .map(|s| json!(s.0))
                    .map_err(message)
                }
                Handler::SchedulesList => host
                    .engine
                    .call(move |e| e.schedules(space))
                    .await
                    .map(|s| json!(s))
                    .map_err(message),
                Handler::SchedulesRemove => {
                    let target = argument(args, 0)?;
                    host.change(move |e| {
                        e.active(scope)?;
                        e.unschedule(space, target)
                    })
                    .await
                    .map(|_| Value::Null)
                    .map_err(message)
                }
                Handler::AgentSpawn => self.spawn_agent(argument(args, 0)?).await,
                Handler::AgentSteer => {
                    let target: RunId = argument(args, 0)?;
                    let text: String = argument(args, 1)?;
                    host.submit(move |e| {
                        e.control_from(space, target, Command::Steer(Steer::new(text)), Some(scope))
                    })
                    .await
                    .map(|_| Value::Null)
                    .map_err(message)
                }
                Handler::AgentResult => self.agent_result(argument(args, 0)?).await,
                Handler::Coordinate => self.coordinate(name, args).await,
            }
        })
    }

    /// Works out a file change before asking about it, so a mistaken edit fails at once and the
    /// approval shows the resulting lines. The returned arguments pin the content it was based on.
    pub(super) async fn preview(
        &self,
        handler: Handler,
        args: &[Value],
    ) -> Result<Option<(String, Vec<Value>)>, String> {
        let Handler::Workspace(
            op @ (WorkspaceOp::FsEdit | WorkspaceOp::FsWrite | WorkspaceOp::FsPatch),
        ) = handler
        else {
            return Ok(None);
        };
        let workspace = self.workspace.clone().ok_or("No project selected")?;
        let path = workspace.relative(argument(args, 0)?);
        let content = args.get(1).ok_or("Missing argument")?.clone();
        let target = path.clone();
        let preview = if matches!(op, WorkspaceOp::FsEdit) {
            if args.len() > 2 {
                return Err("fs.edit takes a path and a list of edits".into());
            }
            let edits: Vec<Edit> = argument(args, 1)?;
            file(move || workspace.preview_edit(&target, &edits)).await?
        } else {
            let text: String = argument(args, 1)?;
            let expected = if matches!(op, WorkspaceOp::FsPatch) {
                Some(argument::<Patch>(args, 2)?.expected_hash)
            } else {
                options::<Write>(args, 2)?.expected_hash
            };
            file(move || workspace.preview_write(&target, &text, expected.as_deref())).await?
        };
        let mut pinned = vec![json!(path), content];
        if let Some(hash) = preview.hash {
            pinned.push(json!({"expectedHash":hash}));
        }
        Ok(Some((format!("{path}\n{}", preview.detail), pinned)))
    }

    async fn workspace_operation(&self, op: WorkspaceOp, args: &[Value]) -> Output {
        let workspace = self.workspace.clone().ok_or("No project selected")?;
        let first = || argument::<String>(args, 0);
        let path = || first().map(|path| workspace.relative(path));
        match op {
            WorkspaceOp::FsRead => {
                let path = path()?;
                let page: Page = options(args, 1)?;
                file(move || workspace.read(&path, page.offset, page.limit)).await
            }
            WorkspaceOp::FsList => {
                let path = workspace.relative(options(args, 0)?);
                file(move || workspace.list(&path)).await
            }
            WorkspaceOp::FsGlob => {
                let pattern = first()?;
                let base = workspace.relative(options::<Glob>(args, 1)?.path);
                file(move || workspace.find(&base, &pattern, None)).await
            }
            WorkspaceOp::FsSearch => {
                let text = first()?;
                let search: Search = options(args, 1)?;
                let base = workspace.relative(search.path);
                file(move || {
                    let needle = matcher(&text, search.regex)?;
                    let pattern = search.glob.as_deref().unwrap_or("**/*");
                    workspace.find(&base, pattern, Some(&needle))
                })
                .await
            }
            WorkspaceOp::FsEdit => {
                let path = path()?;
                let edits: Vec<Edit> = argument(args, 1)?;
                let opts: Patch = argument(args, 2)?;
                file(move || workspace.edit(&path, &edits, &opts.expected_hash)).await
            }
            WorkspaceOp::FsWrite => {
                let path = path()?;
                let text: String = argument(args, 1)?;
                let opts: Write = options(args, 2)?;
                file(move || match opts.expected_hash {
                    Some(hash) => workspace.replace(&path, &text, &hash),
                    None => workspace.create(&path, &text),
                })
                .await
            }
            WorkspaceOp::FsPatch => {
                let path = path()?;
                let text: String = argument(args, 1)?;
                let opts: Patch = argument(args, 2)?;
                file(move || workspace.replace(&path, &text, &opts.expected_hash)).await
            }
            WorkspaceOp::ShellExec => {
                let opts: Shell = options(args, 1)?;
                let command = first()?;
                let base = workspace.relative(opts.cwd);
                let directory = file(move || workspace.working_directory(&base)).await?;
                process::shell(
                    &directory,
                    &command,
                    opts.timeout.unwrap_or(120).clamp(1, 600),
                    opts.max_bytes
                        .unwrap_or(SHELL_OUTPUT)
                        .clamp(1024, 64 * 1024),
                )
                .await
                .map_err(|e| e.to_string())
            }
            WorkspaceOp::SkillsList => {
                let skills = tokio::task::spawn_blocking(move || project::catalog(&workspace.root))
                    .await
                    .map_err(|e| e.to_string())?
                    .map_err(message)?;
                Ok(json!(skills))
            }
            WorkspaceOp::SkillsLoad => {
                let skill = first()?;
                let project =
                    tokio::task::spawn_blocking(move || project::load(&workspace.root, &[skill]))
                        .await
                        .map_err(|e| e.to_string())?
                        .map_err(message)?;
                Ok(json!(
                    project.skills.first().ok_or("Missing skill")?.instructions
                ))
            }
        }
    }

    /// Gives a conversation's work a task even when the model skips tasks.create, so it can be followed.
    pub(in crate::execution) async fn track(&self) -> Result<(), String> {
        let scope = self.scope;
        let axum::Json(()) = self
            .host
            .change(move |e| {
                if e.current(scope)?.is_none() {
                    let goal = e.active(scope)?.task;
                    e.create_task(scope, crate::engine::tasks::Create::new(goal))?;
                }
                Ok(())
            })
            .await
            .map_err(message)?;
        Ok(())
    }

    async fn spawn_agent(&self, request: Spawn) -> Output {
        let scope = self.scope;
        let host = self.host;
        let space = scope.space;
        let model = match request.harness.as_deref().unwrap_or("dux") {
            "dux" if request.model.as_deref() != Some("external:codex") => {
                request.model.unwrap_or_else(|| self.model.into())
            }
            "codex" => "external:codex".into(),
            _ => return Err("Unknown harness".into()),
        };
        if model.is_empty() {
            return Err("Supply a model for a standalone script".into());
        }
        let task = match request.input {
            Some(input) => format!("{} · {input}", request.task),
            None => request.task,
        };
        if self.part == Part::Conversation {
            self.track().await?;
        }
        let key = Uuid::new_v4();
        let mut changes = host.changed.subscribe();
        let deadline = tokio::time::Instant::now() + SPAWN_WAIT;
        loop {
            let prompt = Prompt {
                request_id: key,
                ..Prompt::new(model.clone(), task.clone())
            };
            let peers = request.peers.clone();
            let result = host
                .submit(move |e| {
                    e.active(scope)?;
                    e.admit(
                        space,
                        prompt,
                        Some(Admission {
                            link: Some(crate::engine::workflows::Link::Child(peers)),
                            execute: None,
                            parent: Some(scope.run),
                            schedule: None,
                        }),
                    )
                })
                .await;
            match result {
                // Every slot is taken. Wait for a helper to finish.
                Err(Fault::Busy) if tokio::time::Instant::now() < deadline => {
                    if tokio::time::timeout(Duration::from_secs(1), changes.changed())
                        .await
                        .is_ok_and(|change| change.is_err())
                    {
                        return Err("Server stopped".into());
                    }
                }
                other => return other.map(|r| json!(r.0.id)).map_err(message),
            }
        }
    }

    async fn agent_result(&self, target: RunId) -> Output {
        let scope = self.scope;
        let host = self.host;
        let mut changes = host.changed.subscribe();
        tokio::time::timeout(Duration::from_secs(900), async {
            loop {
                let child = host
                    .engine
                    .call(move |e| e.child(scope.run, target))
                    .await
                    .map_err(message)?;
                match child.status {
                    Status::Generating | Status::AwaitingApproval { .. } => changes
                        .changed()
                        .await
                        .map_err(|_closed| "Server stopped")?,
                    Status::Completed => {
                        return Ok(json!(child.chat.ok_or("Missing response")?.answer()));
                    }
                    _ => return Err(format!("Child task {}", child.status.label())),
                }
            }
        })
        .await
        .map_err(|_elapsed| "Child is still working")?
    }

    async fn plugin(&mut self, id: Uuid, name: &str, args: &[Value], depth: u8) -> Output {
        let host = self.host;
        let plugin = host
            .code
            .plugins
            .operations
            .get(name)
            .ok_or("Unknown plugin")?;
        let input: Value = argument(args, 0)?;
        if !plugins::valid(&plugin.signature.input, &input) {
            return Err("Invalid plugin input".into());
        }
        let job = Job {
            source: plugin.source.as_ref().clone(),
            input,
            api: self.catalog(true),
            plugin: Some(plugin.method.clone()),
        };
        let result = self.drive(id, job, depth).await?;
        if !plugins::valid(&plugin.signature.output, &result) {
            return Err("Invalid plugin output".into());
        }
        Ok(result)
    }
}
