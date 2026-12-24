pub(crate) mod api;
mod coordination;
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
        chat::{Generation, Part, Progress},
        code::Scope,
    },
};
use dux_agent::{ModelRequest, review};
use dux_codemode::{Frame, Job, SOURCE_LIMIT};
use dux_protocol::Usage;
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
    pub(crate) fn profile(&self) -> &Path {
        &self.home
    }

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

/// Pieces of evidence remembered for later checks in the same run.
const REMEMBERED: usize = 64;

/// What a run's code has seen and done, kept across calls for the safety check.
#[derive(Default)]
pub(crate) struct Trail {
    seen: std::collections::VecDeque<String>,
    /// Tokens the safety check used since the last call.
    pub usage: Option<Usage>,
}

impl Trail {
    /// Starts from what the model read in earlier attempts, so continuing never hides where
    /// its next action came from.
    pub fn resumed(transcript: &[Value]) -> Self {
        let mut trail = Self::default();
        for result in dux_agent::transcript::results(transcript) {
            trail.keep(result);
        }
        trail
    }

    fn keep(&mut self, evidence: &str) {
        if self.seen.len() >= REMEMBERED {
            self.seen.pop_front();
        }
        self.seen
            .push_back(review::clip(evidence, review::EXCERPT).into_owned());
    }
}

struct Runner<'a> {
    trail: &'a mut Trail,
    /// The conversation that led to this code. A script has none.
    request: Option<&'a ModelRequest>,
    host: &'a Host,
    scope: Scope,
    workspace: Option<fs::Workspace>,
    remaining: usize,
    model: &'a str,
    part: Part,
    report: bool,
    personal: bool,
    auto: bool,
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
    pub(crate) async fn read_approved(&self, root: String, path: String) -> Result<Value> {
        let workspace = fs::Workspace {
            root: root.into(),
            home: self.code.home.clone(),
        };
        tokio::task::spawn_blocking(move || workspace.read(&path, None, None))
            .await
            .map_err(|e| Fault::Storage(e.into()))?
            .map_err(|_e| Fault::Invalid("Cannot read the approved file"))
    }

    pub(crate) async fn run_code(
        &self,
        job: &Generation,
        source: Option<(String, String)>,
        request: Option<&ModelRequest>,
        trail: &mut Trail,
    ) -> Result<Value> {
        let mut runner = Runner {
            trail,
            request,
            host: self,
            scope: Scope {
                space: job.space,
                run: job.id,
                attempt: job.attempt,
            },
            workspace: job.directory.clone().map(|root| fs::Workspace {
                root,
                home: self.code.home.clone(),
            }),
            remaining: 64,
            model: &job.model,
            part: job.part,
            report: job.report,
            personal: job.personal,
            auto: job.auto,
        };
        let (source, provider, input) = if let Some((id, source)) = source {
            (source, Some(id), json!({}))
        } else {
            let request = job.execute.as_ref().ok_or(Fault::Missing)?;
            let source = match &request.program {
                dux_protocol::Program::Eval { source } => source.clone(),
                dux_protocol::Program::Run { script } => runner.source(script.clone()).await?,
            };
            // Whoever queued this script may have passed text from elsewhere.
            runner
                .trail
                .seen
                .push_back(json!({"script_input":request.input}).to_string());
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

impl Runtime {
    pub(crate) fn capabilities(&self) -> Value {
        let hooks: std::collections::BTreeMap<_, _> = self
            .plugins
            .hooks
            .iter()
            .map(|(hook, plugins)| (hook, plugins.keys().collect::<Vec<_>>()))
            .collect();
        let modes = self
            .plugins
            .hooks
            .get("message.delivery")
            .map(|m| m.keys().collect::<Vec<_>>())
            .unwrap_or_default();
        json!({"apiVersion":1,"operations":operations::names().map(str::to_owned).chain(self.plugins.operations.keys().cloned()).collect::<Vec<_>>(),
           "hooks":hooks,"delivery":{"default":"steer","plugins":modes}})
    }

    pub(crate) async fn isolated(
        &self,
        source: String,
        input: Value,
        hook: Option<&str>,
    ) -> Result<Value> {
        let mut worker = self.pool.take().map_err(|e| Fault::Storage(e.into()))?;
        let job = Job {
            source,
            input,
            api: Default::default(),
            plugin: hook.map(|name| format!("hook:{name}")),
        };
        worker
            .start(job)
            .await
            .map_err(|e| Fault::Storage(e.into()))?;
        match worker.next().await {
            Ok(Frame::Done(v)) => Ok(v),
            _ => Err(Fault::Invalid("Invalid or failed isolated hook")),
        }
    }

    pub(crate) async fn defer(
        &self,
        delivery: &dux_protocol::Delivery,
        text: &str,
        running: bool,
    ) -> Result<bool> {
        let source = self
            .plugins
            .hooks
            .get("message.delivery")
            .and_then(|p| p.get(&delivery.plugin))
            .ok_or(Fault::Invalid("Requested delivery plugin is unavailable"))?;
        if !matches!(delivery.mode.as_str(), "later" | "default") {
            return Err(Fault::Invalid("Unknown delivery mode"));
        }
        let result=self.isolated(source.as_ref().clone(),json!({"text":text,"mode":delivery.mode,"running":running,"targetRunId":delivery.target_run_id}),Some("message.delivery")).await?;
        if result == json!({"action":"pass"}) {
            Ok(false)
        } else if result == json!({"action":"defer","until":"run.settled"}) {
            Ok(true)
        } else {
            Err(Fault::Invalid("Invalid message delivery proposal"))
        }
    }

    pub(crate) async fn rank(&self, text: &str, board: &mut Value) -> bool {
        let Some(items) = board.get_mut("candidates").and_then(Value::as_array_mut) else {
            return true;
        };
        let mut ok = true;
        if let Some(plugins) = self.plugins.hooks.get("context.rank") {
            for source in plugins.values() {
                let candidates = items
                    .iter()
                    .map(|v| json!({"id":v.get("id"),"title":v.get("title")}))
                    .collect::<Vec<_>>();
                let result = self
                    .isolated(
                        source.as_ref().clone(),
                        json!({"text":text,"candidates":candidates}),
                        Some("context.rank"),
                    )
                    .await;
                let Ok(Value::Array(ids)) = result else {
                    ok = false;
                    continue;
                };
                if !dux_agent::routing::reorder(items, &ids) {
                    ok = false;
                }
            }
        }
        items.truncate(3);
        ok
    }

    pub(crate) async fn settled(&self, event: &dux_protocol::TaskEvent) -> Result<Value> {
        let input = json!({"eventId":event.id,"taskId":event.task_id,"runId":event.run_id,"outcome":event.data.get("outcome"),"required":true});
        let mut result = json!({"action":"record"});
        if let Some(plugins) = self.plugins.hooks.get("agent.settled") {
            for source in plugins.values() {
                let proposal = self
                    .isolated(
                        source.as_ref().clone(),
                        input.clone(),
                        Some("agent.settled"),
                    )
                    .await?;
                if proposal == json!({"action":"wake","target":"owner"}) {
                    result = proposal
                } else if proposal != json!({"action":"record"}) {
                    return Err(Fault::Invalid("Invalid settlement proposal"));
                }
            }
        }
        Ok(result)
    }
}
