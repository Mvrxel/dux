pub(crate) mod api;
#[cfg(target_os = "linux")]
mod fs;
#[cfg(not(target_os = "linux"))]
mod unsupported;
#[cfg(not(target_os = "linux"))]
use unsupported as fs;
mod operations;
mod plugins;
#[cfg(target_os = "linux")]
pub(crate) mod process;
#[cfg(not(target_os = "linux"))]
pub(crate) use unsupported::process;
mod worker;

use crate::{
    Fault, Host, Result,
    engine::{
        chat::{Generation, Progress},
        code::Scope,
    },
};
use dux_codemode::{Frame, Job, SOURCE_LIMIT};
use futures_util::future::BoxFuture;
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    time::Instant,
};
use uuid::Uuid;

pub(crate) struct Runtime {
    pool: worker::Pool,
    plugins: plugins::Plugins,
    home: PathBuf,
}

impl Runtime {
    pub(crate) async fn new(home: &Path) -> std::io::Result<Self> {
        let pool = worker::Pool::new();
        let plugins = if cfg!(target_os = "linux") {
            pool.warm()?;
            plugins::load(home, &pool).await?
        } else {
            plugins::Plugins::new()
        };
        Ok(Self {
            pool,
            plugins,
            home: home.canonicalize()?,
        })
    }
}

struct Runner<'a> {
    host: &'a Host,
    scope: Scope,
    workspace: fs::Workspace,
    remaining: usize,
    model: &'a str,
}

fn message(fault: Fault) -> String {
    match fault {
        Fault::Invalid(s) | Fault::Conflict(s) | Fault::Provider(s) => s.into(),
        Fault::Busy => "Server busy".into(),
        Fault::Missing => "No matching resource in this space".into(),
        Fault::Storage(e) => {
            eprintln!("Code storage error: {e}");
            "Storage error".into()
        }
    }
}

impl Host {
    pub(crate) async fn run_code(
        &self,
        job: &Generation,
        source: Option<(String, String)>,
    ) -> Result<Value> {
        let mut runner = Runner {
            host: self,
            scope: Scope {
                space: job.space,
                run: job.id,
                attempt: job.attempt,
            },
            workspace: fs::Workspace {
                root: job.directory.clone(),
                home: self.code.home.clone(),
            },
            remaining: 64,
            model: &job.model,
        };
        let (source, provider, input) = if let Some((id, source)) = source {
            (source, Some(id), json!({}))
        } else {
            let request = job.execute.as_ref().ok_or(Fault::Missing)?;
            let source = match &request.program {
                dux_protocol::Program::Eval { source } => source.clone(),
                dux_protocol::Program::Run { script } => runner.source(script.clone()).await?,
            };
            (source, None, request.input.clone())
        };
        let (id, output) = runner.call(source, input, provider, None, 0).await?;
        match output {
            Ok(value) if job.execute.is_none() => Ok(json!({"call":id,"value":value})),
            Ok(value) => Ok(value),
            Err(error) if job.execute.is_none() => Ok(json!({"call":id,"error":error})),
            Err(error) => {
                self.persist(job, Progress::Text(json!({"error":error}).to_string()))
                    .await?;
                Err(Fault::Provider(
                    "Script failed. Inspect the call in Activity.",
                ))
            }
        }
    }
}

type Output = std::result::Result<Value, String>;

impl Runner<'_> {
    fn call(
        &mut self,
        source: String,
        input: Value,
        provider: Option<String>,
        parent: Option<Uuid>,
        depth: u8,
    ) -> BoxFuture<'_, Result<(Uuid, Output)>> {
        Box::pin(async move {
            if source.len() > SOURCE_LIMIT || depth > 4 {
                return Err(Fault::Invalid("Script source or nesting limit exceeded"));
            }
            let scope = self.scope;
            let stored = source.clone();
            let id = self
                .host
                .change(move |e| e.begin_call(scope, stored, provider, parent))
                .await?
                .0;
            let start = Instant::now();
            let job = Job {
                source,
                input,
                api: self.catalog(false),
                plugin: None,
            };
            let result = self.drive(id, job, depth).await;
            let elapsed =
                i64::try_from(start.elapsed().as_millis()).map_err(|e| Fault::Storage(e.into()))?;
            let saved = match &result {
                Ok(value) => value.clone(),
                Err(e) => json!({"error":e}),
            };
            let success = result.is_ok();
            let axum::Json(()) = self
                .host
                .change(move |e| e.end_call(scope, id, saved, success, elapsed))
                .await?;
            Ok((id, result))
        })
    }

    async fn drive(&mut self, id: Uuid, job: Job, depth: u8) -> Output {
        let mut worker = self.host.code.pool.take().map_err(|e| e.to_string())?;
        let plugin = job.plugin.is_some();
        worker.start(job).await.map_err(|e| e.to_string())?;
        loop {
            match worker.next().await.map_err(|e| e.to_string())? {
                Frame::Error(text) => return Err(text.chars().take(512).collect()),
                Frame::Done(value) => return Ok(value),
                Frame::Call { name, args } => {
                    self.remaining = self
                        .remaining
                        .checked_sub(1)
                        .ok_or("Operation limit exceeded")?;
                    let reply = self.operation(id, name, args, depth, plugin).await;
                    worker.reply(reply).await.map_err(|e| e.to_string())?;
                }
            }
        }
    }
}
