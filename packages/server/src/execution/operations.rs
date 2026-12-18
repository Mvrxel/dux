use super::{Output, Runner, message, plugins, process};
use crate::{
    engine::{chat::Command, code::Admission},
    project,
};
use dux_codemode::Job;
use dux_protocol::{Prompt, RunId, Save, Schedule, Status, Steer};
use futures_util::future::BoxFuture;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::BTreeMap, time::Duration};
use uuid::Uuid;

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Patch {
    expected_hash: String,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct Search {
    glob: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct Shell {
    timeout: Option<u64>,
}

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

enum Access {
    Read,
    Local,
    Approval,
}
use Access::{Approval, Local, Read};

struct Spec {
    name: &'static str,
    signature: &'static str,
    access: Access,
}

const BUILTINS: &[Spec] = &[
    Spec {
        name: "space.search",
        signature: "(query, {topicId?, limit?}?)",
        access: Local,
    },
    Spec {
        name: "topics.list",
        signature: "()",
        access: Local,
    },
    Spec {
        name: "topics.get",
        signature: "(id)",
        access: Local,
    },
    Spec {
        name: "topics.remember",
        signature: "({id?,title,brief,sources})",
        access: Local,
    },
    Spec {
        name: "chat.reply",
        signature: "(parts) -> return directive",
        access: Local,
    },
    Spec {
        name: "tasks.list",
        signature: "()",
        access: Local,
    },
    Spec {
        name: "tasks.get",
        signature: "(id)",
        access: Local,
    },
    Spec {
        name: "tasks.current",
        signature: "()",
        access: Local,
    },
    Spec {
        name: "tasks.create",
        signature: "({goal,notify?: 'auto'|'always'|'never'|'on_failure'})",
        access: Local,
    },
    Spec {
        name: "tasks.steer",
        signature: "(id,text,{expectedRevision})",
        access: Approval,
    },
    Spec {
        name: "tasks.wait",
        signature: "({until?: 'all'|'any',question?}?) -> return directive",
        access: Local,
    },
    Spec {
        name: "tasks.complete",
        signature: "({summary,reply?}) -> return directive",
        access: Local,
    },
    Spec {
        name: "tasks.fail",
        signature: "({reason,reply?}) -> return directive",
        access: Local,
    },
    Spec {
        name: "tasks.block",
        signature: "({question}) -> return directive",
        access: Local,
    },
    Spec {
        name: "agent.send",
        signature: "(to,text)",
        access: Local,
    },
    Spec {
        name: "agent.ask",
        signature: "(to,text,{timeoutSeconds?}?)",
        access: Local,
    },
    Spec {
        name: "agent.answer",
        signature: "(questionId,text)",
        access: Local,
    },
    Spec {
        name: "workflows.list",
        signature: "()",
        access: Local,
    },
    Spec {
        name: "workflows.get",
        signature: "(reference)",
        access: Local,
    },
    Spec {
        name: "workflows.save",
        signature: "({schemaVersion:1,name,steps})",
        access: Local,
    },
    Spec {
        name: "workflows.run",
        signature: "(reference,input?)",
        access: Approval,
    },
    Spec {
        name: "hooks.on",
        signature: "({event,script,scope?: 'task'|'space',allowScript?})",
        access: Approval,
    },
    Spec {
        name: "hooks.off",
        signature: "(id)",
        access: Approval,
    },
    Spec {
        name: "checks.watch",
        signature: "({connector,repository,revision,build})",
        access: Approval,
    },
    Spec {
        name: "fs.read",
        signature: "(path) -> {path, text, hash}",
        access: Read,
    },
    Spec {
        name: "fs.glob",
        signature: "(pattern) -> path[]",
        access: Read,
    },
    Spec {
        name: "fs.search",
        signature: "(literal, {glob}?) -> {path, line, text}[]",
        access: Read,
    },
    Spec {
        name: "fs.patch",
        signature: "(path, replacementText, {expectedHash}) -> {path, hash}",
        access: Approval,
    },
    Spec {
        name: "shell.exec",
        signature: "(command, {timeout}?) -> {stdout, stderr, code}, timeout in seconds",
        access: Approval,
    },
    Spec {
        name: "skills.list",
        signature: "() -> {name, description}[]",
        access: Local,
    },
    Spec {
        name: "skills.load",
        signature: "(name) -> instructions",
        access: Local,
    },
    Spec {
        name: "scripts.list",
        signature: "() -> reference[]",
        access: Local,
    },
    Spec {
        name: "scripts.save",
        signature: "({name, from: completedCallId}) -> reference",
        access: Local,
    },
    Spec {
        name: "scripts.run",
        signature: "(reference, input?) -> result",
        access: Local,
    },
    Spec {
        name: "schedules.create",
        signature: "({script, cron, timezone?, notify?, input?}) -> schedule",
        access: Approval,
    },
    Spec {
        name: "schedules.list",
        signature: "() -> schedule[]",
        access: Local,
    },
    Spec {
        name: "schedules.remove",
        signature: "(id)",
        access: Approval,
    },
    Spec {
        name: "agent.spawn",
        signature: "({task, harness?: 'dux'|'codex', model?, input?, peers?}) -> {id, steer(text), result()}",
        access: Approval,
    },
    Spec {
        name: "agent.steer",
        signature: "(childId, text)",
        access: Approval,
    },
    Spec {
        name: "agent.result",
        signature: "(childId) -> answer",
        access: Local,
    },
];

pub(super) fn argument<T: serde::de::DeserializeOwned>(
    args: &[Value],
    index: usize,
) -> Result<T, String> {
    serde_json::from_value(args.get(index).ok_or("Missing argument")?.clone())
        .map_err(|e| e.to_string())
}

fn options<T: serde::de::DeserializeOwned + Default>(args: &[Value]) -> Result<T, String> {
    if args.len() == 1 {
        Ok(T::default())
    } else {
        argument(args, 1)
    }
}

async fn file<T: serde::Serialize + Send + 'static>(
    f: impl FnOnce() -> std::io::Result<T> + Send + 'static,
) -> Output {
    let value = tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())?;
    serde_json::to_value(value).map_err(|e| e.to_string())
}

impl Runner<'_> {
    pub(super) fn catalog(&self, readonly: bool) -> BTreeMap<String, String> {
        let mut items: BTreeMap<_, _> = BUILTINS
            .iter()
            .filter(|op| !readonly || matches!(op.access, Read))
            .map(|op| (op.name.to_owned(), format!("{}{}", op.name, op.signature)))
            .collect();
        if !readonly {
            for (name, plugin) in &self.host.code.plugins.operations {
                items.insert(
                    name.clone(),
                    format!(
                        "{}({}) -> {}",
                        name, plugin.signature.input, plugin.signature.output
                    ),
                );
            }
        }
        items
    }

    pub(super) async fn operation(
        &mut self,
        id: Uuid,
        name: String,
        args: Vec<Value>,
        depth: u8,
        readonly: bool,
    ) -> Output {
        let detail = match BUILTINS
            .iter()
            .find(|op| op.name == name)
            .map(|op| &op.access)
        {
            Some(Read) => None,
            _ if readonly => return Err("Plugins can only read project files".into()),
            Some(Local) => None,
            Some(Approval) => {
                let text = serde_json::to_string_pretty(&args).map_err(|e| e.to_string())?;
                if text.len() > 32 * 1024
                    || text
                        .chars()
                        .any(|c| matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
                {
                    return Err("Operation too large or uses hidden direction controls".into());
                }
                let warning = match name.as_str() {
                    "shell.exec" => " · runs as your OS user with filesystem and network access",
                    "agent.spawn" | "workflows.run" | "checks.watch" => {
                        " · may use model credits and up to three coordinator turns"
                    }
                    "agent.steer" | "tasks.steer" => " · may use model credits",
                    _ => "",
                };
                Some(format!("{name}{warning}\n{text}"))
            }
            None if self.host.code.plugins.operations.contains_key(&name) => None,
            None => return Err("Unknown operation".into()),
        };
        let scope = self.scope;
        let label = if matches!(
            name.as_str(),
            "fs.read" | "fs.patch" | "fs.glob" | "scripts.run" | "skills.load"
        ) && let Some(path) = args.first().and_then(Value::as_str)
        {
            format!(
                "{name} · {}",
                path.chars()
                    .filter(|c| !c.is_control())
                    .take(120)
                    .collect::<String>()
            )
        } else {
            name.clone()
        };
        let operation = name.clone();
        let (op, approval) = self
            .host
            .change(move |e| e.begin_op(scope, id, operation, label, detail))
            .await
            .map_err(message)?
            .0;
        if let Some(approval) = approval {
            if !approval.await.map_err(|_closed| "Approval expired")? {
                return Err("Operation denied".into());
            }
            self.host
                .engine
                .call(move |e| e.active(scope))
                .await
                .map_err(message)?;
        }
        let result = self.invoke(id, &name, &args, depth).await;
        let success = result.is_ok();
        self.host
            .engine
            .call(move |e| e.finish_op(op, success))
            .await
            .map_err(message)?;
        result
    }

    fn invoke<'a>(
        &'a mut self,
        id: Uuid,
        name: &'a str,
        args: &'a [Value],
        depth: u8,
    ) -> BoxFuture<'a, Output> {
        Box::pin(async move {
            let workspace = self.workspace.clone();
            let scope = self.scope;
            let host = self.host;
            let space = scope.space;
            let first = || argument::<String>(args, 0);
            match name {
                "fs.read" => {
                    let path = first()?;
                    file(move || workspace.read(&path)).await
                }
                "fs.glob" => {
                    let pattern = first()?;
                    file(move || workspace.find(&pattern, None)).await
                }
                "fs.search" => {
                    let text = first()?;
                    let search: Search = options(args)?;
                    file(move || {
                        workspace.find(search.glob.as_deref().unwrap_or("**/*"), Some(&text))
                    })
                    .await
                }
                "fs.patch" => {
                    let path = first()?;
                    let text: String = argument(args, 1)?;
                    let opts: Patch = argument(args, 2)?;
                    file(move || workspace.replace(&path, &text, &opts.expected_hash)).await
                }
                "shell.exec" => {
                    let opts: Shell = options(args)?;
                    process::shell(
                        &workspace.root,
                        &first()?,
                        opts.timeout.unwrap_or(30).clamp(1, 120),
                    )
                    .await
                    .map_err(|e| e.to_string())
                }
                "skills.list" => {
                    let skills =
                        tokio::task::spawn_blocking(move || project::catalog(&workspace.root))
                            .await
                            .map_err(|e| e.to_string())?
                            .map_err(message)?;
                    Ok(json!(skills))
                }
                "skills.load" => {
                    let skill = first()?;
                    let project = tokio::task::spawn_blocking(move || {
                        project::load(&workspace.root, &[skill])
                    })
                    .await
                    .map_err(|e| e.to_string())?
                    .map_err(message)?;
                    Ok(json!(
                        project.skills.first().ok_or("Missing skill")?.instructions
                    ))
                }
                "scripts.list" => host
                    .list_scripts(space)
                    .await
                    .map(|s| json!(s))
                    .map_err(message),
                "scripts.save" => {
                    let save: Save = argument(args, 0)?;
                    host.change(move |e| {
                        e.active(scope)?;
                        e.save_script(space, save)
                    })
                    .await
                    .map(|s| json!(s.0))
                    .map_err(message)
                }
                "scripts.run" => {
                    let code = self.source(first()?).await.map_err(message)?;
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
                "schedules.create" => {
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
                "schedules.list" => host
                    .engine
                    .call(move |e| e.schedules(space))
                    .await
                    .map(|s| json!(s))
                    .map_err(message),
                "schedules.remove" => {
                    let target = argument(args, 0)?;
                    host.change(move |e| {
                        e.active(scope)?;
                        e.unschedule(space, target)
                    })
                    .await
                    .map(|_| Value::Null)
                    .map_err(message)
                }
                "agent.spawn" => {
                    let request: Spawn = argument(args, 0)?;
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
                    let prompt = Prompt::new(model, task);
                    host.submit(move |e| {
                        e.active(scope)?;
                        e.admit(
                            space,
                            prompt,
                            Some(Admission {
                                link: Some(crate::engine::workflows::Link::Child(request.peers)),
                                execute: None,
                                parent: Some(scope.run),
                                schedule: None,
                            }),
                        )
                    })
                    .await
                    .map(|r| json!(r.0.id))
                    .map_err(message)
                }
                "agent.steer" => {
                    let target: RunId = argument(args, 0)?;
                    let text: String = argument(args, 1)?;
                    host.submit(move |e| {
                        e.control_from(space, target, Command::Steer(Steer::new(text)), Some(scope))
                    })
                    .await
                    .map(|_| Value::Null)
                    .map_err(message)
                }
                "agent.result" => {
                    let target: RunId = argument(args, 0)?;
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
                                    return Ok(json!(
                                        child.chat.ok_or("Missing response")?.answer()
                                    ));
                                }
                                _ => return Err(format!("Child task {}", child.status.label())),
                            }
                        }
                    })
                    .await
                    .map_err(|_elapsed| "Child is still working")?
                }
                _ if BUILTINS.iter().any(|op| op.name == name) => self.coordinate(name, args).await,
                _ => {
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
        })
    }
}

pub(super) fn names() -> impl Iterator<Item = &'static str> {
    BUILTINS.iter().map(|op| op.name)
}
