use crate::{
    Engine, Fault, Host, Result,
    engine::chat::{Command, Generation, Progress},
};
use axum::{
    Json,
    extract::{Path, State},
};
use dux_agent::{Action, CodeCall, Context, Input, ModelRequest};
use dux_protocol::{Control, Prompt, Run, RunId, Steer, Usage};
use futures_util::future::BoxFuture;
use serde_json::{Value, json};
use std::time::Duration;
use tokio::sync::mpsc;

pub(crate) struct Completion {
    pub usage: Option<Usage>,
    pub items: Vec<Value>,
    pub calls: Vec<CodeCall>,
}

pub(crate) trait ModelProvider: Send + Sync {
    fn stream<'a>(
        &'a self,
        model: &'a str,
        request: &'a ModelRequest,
        output: mpsc::Sender<String>,
    ) -> BoxFuture<'a, Result<Completion>>;
}

pub(super) async fn send(
    State(host): State<Host>,
    Path(space): Path<i64>,
    Json(input): Json<Prompt>,
) -> Result<Json<Run>> {
    host.submit(move |engine| engine.prompt(space, input)).await
}

pub(super) async fn steer(
    State(host): State<Host>,
    Path((space, id)): Path<(i64, RunId)>,
    Json(input): Json<Steer>,
) -> Result<Json<Run>> {
    host.submit(move |engine| engine.control(space, id, Command::Steer(input)))
        .await
}

pub(super) async fn cancel(
    State(host): State<Host>,
    Path((space, id)): Path<(i64, RunId)>,
    Json(input): Json<Control>,
) -> Result<Json<Run>> {
    host.submit(move |engine| engine.control(space, id, Command::Cancel(input)))
        .await
}

pub(super) async fn resume(
    State(host): State<Host>,
    Path((space, id)): Path<(i64, RunId)>,
    Json(input): Json<Control>,
) -> Result<Json<Run>> {
    host.submit(move |engine| engine.control(space, id, Command::Resume(input)))
        .await
}

impl Host {
    pub(crate) async fn submit(
        &self,
        command: impl FnOnce(&mut Engine) -> Result<(Run, Option<Generation>)> + Send + 'static,
    ) -> Result<Json<Run>> {
        let dispatch = self.dispatcher();
        self.change(move |engine| {
            let (run, next) = command(engine)?;
            dispatch(engine, next);
            Ok(run)
        })
        .await
    }

    fn dispatcher(&self) -> impl FnOnce(&mut Engine, Option<Generation>) + Send + use<> {
        let runtime = tokio::runtime::Handle::current();
        let host = self.clone();
        move |engine, next| {
            if let Some(job) = next {
                let id = job.id;
                let handle = runtime.spawn(host.generate(job));
                if let Some(old) = engine.streams.insert(id, handle.abort_handle()) {
                    old.abort();
                }
            }
        }
    }

    pub(crate) async fn schedule_loop(self) {
        let mut stop = self.shutdown.subscribe();
        let mut interval = tokio::time::interval(Duration::from_secs(1));
        loop {
            tokio::select! {
                _=stop.wait_for(|done|*done)=>break,
                _=interval.tick()=>{}
            }
            let dispatch = self.dispatcher();
            let changed = self.changed.clone();
            let result = self
                .engine
                .call(move |e| {
                    if let Some((_, job)) = e.due(jiff::Timestamp::now())? {
                        dispatch(e, job);
                        changed.send_replace(());
                    }
                    Ok(())
                })
                .await;
            if let Err(e) = result
                && !matches!(e, Fault::Busy)
            {
                eprintln!("Cannot start schedule: {e:?}")
            }
        }
    }

    async fn prepare(&self, job: &Generation) -> Result<ModelRequest> {
        let directory = job.directory.clone();
        let names = job.skills.clone();
        let project = tokio::task::spawn_blocking(move || crate::project::load(&directory, &names))
            .await
            .map_err(|e| Fault::Storage(e.into()))??;
        let input = Context {
            project: project.instructions.as_deref(),
            skills: &project.skills,
            history: &job.history,
            current: &job.current,
            budget_bytes: 64 * 1024,
        };
        let Action::Generate(request) = self
            .agent
            .next(Input::Prompt(input))
            .map_err(|e| Fault::Invalid(e.0))?
        else {
            return Err(Fault::Invalid("Agent did not request a response."));
        };
        let mut sources = Vec::new();
        if project.instructions.is_some() {
            sources.push("AGENTS.md");
        }
        sources.extend(job.skills.iter().map(String::as_str));
        if !sources.is_empty() {
            self.persist(
                job,
                Progress::Context(format!("Loaded {}", sources.join(", "))),
            )
            .await?;
        }
        Ok(request)
    }

    async fn respond(&self, job: &Generation) -> Result<Option<Usage>> {
        if job.execute.is_some() {
            let result = self.run_code(job, None).await?;
            self.persist(job, Progress::Text(result.to_string()))
                .await?;
            return Ok(None);
        }
        if job.model == "external:codex" {
            let task = job
                .current
                .iter()
                .map(|m| m.text.as_str())
                .collect::<Vec<_>>()
                .join("\n");
            let reply = crate::execution::process::codex(&job.directory, &task)
                .await
                .map_err(|error| {
                    eprintln!("Agent process failed: {error}");
                    Fault::Provider("Could not run the external agent")
                })?;
            self.persist(job, Progress::Text(reply)).await?;
            return Ok(None);
        }
        let mut request = self.prepare(job).await?;
        let mut usage = None;
        let mut ids = std::collections::BTreeSet::new();
        for _ in 0..12 {
            let (tx, mut rx) = mpsc::channel::<String>(32);
            let host = self;
            let active = job;
            let flush = async move {
                let mut answer = String::new();
                while let Some(mut text) = rx.recv().await {
                    let until = tokio::time::Instant::now() + Duration::from_millis(40);
                    while text.len() < 4096 {
                        let Ok(Some(delta)) = tokio::time::timeout_at(until, rx.recv()).await
                        else {
                            break;
                        };
                        text.push_str(&delta);
                    }
                    answer.push_str(&text);
                    host.persist(active, Progress::Text(text)).await?;
                }
                Ok::<String, Fault>(answer)
            };
            let (result, saved) =
                tokio::join!(self.provider.stream(&job.model, &request, tx), flush);
            let answer = saved?;
            let completion = result?;
            if let Some(count) = completion.usage {
                let total = usage.get_or_insert(Usage {
                    input_tokens: 0,
                    output_tokens: 0,
                });
                total.input_tokens = total.input_tokens.saturating_add(count.input_tokens);
                total.output_tokens = total.output_tokens.saturating_add(count.output_tokens);
            }
            if completion.calls.is_empty() {
                return match self
                    .agent
                    .next(Input::Generated(&answer))
                    .map_err(|e| Fault::Invalid(e.0))?
                {
                    Action::Finish => Ok(usage),
                    _ => Err(Fault::Invalid("Unexpected agent transition")),
                };
            }
            if completion.calls.iter().any(|c| !ids.insert(c.id.clone())) || ids.len() > 16 {
                return Err(Fault::Provider("Duplicate or excessive code calls"));
            }
            request.continuation.extend(completion.items);
            for call in completion.calls {
                let Action::ExecuteCode(call) = self
                    .agent
                    .next(Input::Code(call))
                    .map_err(|e| Fault::Invalid(e.0))?
                else {
                    return Err(Fault::Invalid("Unexpected agent transition"));
                };
                let output = self
                    .run_code(job, Some((call.id.clone(), call.source)))
                    .await?;
                request.continuation.push(json!({"type":"custom_tool_call_output","call_id":call.id,"output":output.to_string()}));
            }
            if serde_json::to_vec(&request.continuation)?.len() > 512 * 1024 {
                return Err(Fault::Provider("Tool context limit exceeded"));
            }
            let Action::Generate(next) = self
                .agent
                .next(Input::Executed(request))
                .map_err(|e| Fault::Invalid(e.0))?
            else {
                return Err(Fault::Invalid("Unexpected agent transition"));
            };
            request = next;
        }
        Err(Fault::Provider("Model step limit reached"))
    }

    async fn generate(self, job: Generation) {
        let mut shutdown = self.shutdown.subscribe();
        let work = self.respond(&job);
        let result = tokio::select! {
            biased;
            _ = shutdown.wait_for(|stop| *stop) => return,
            result = work => result,
        };
        let update = match result {
            Ok(usage) => Progress::Completed(usage),
            Err(Fault::Provider(reason) | Fault::Conflict(reason) | Fault::Invalid(reason)) => {
                Progress::Failed(reason)
            }
            Err(error) => {
                eprintln!("Failed to generate a response: {error:?}");
                Progress::Failed("Could not generate the reply.")
            }
        };
        if let Err(error) = self.persist(&job, update).await {
            eprintln!("Could not finish generation: {error:?}");
        }
    }

    pub(crate) async fn persist(&self, job: &Generation, update: Progress) -> Result<()> {
        let (id, attempt) = (job.id, job.attempt);
        let changed = self.changed.clone();
        let (send, receive) = tokio::sync::oneshot::channel();
        let mut job: crate::Job<Engine> = Box::new(move |engine| {
            let result = engine.progress(id, attempt, update);
            if result.is_ok() {
                changed.send_replace(());
            }
            if send.send(result).is_err() {
                eprintln!("Generation stopped during a write");
            }
        });
        // Apply backpressure to the provider when client requests fill the worker queue.
        loop {
            match self.engine.0.try_send(job) {
                Ok(()) => break,
                Err(std::sync::mpsc::TrySendError::Full(pending)) => {
                    job = pending;
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
                Err(std::sync::mpsc::TrySendError::Disconnected(_)) => {
                    return Err(Fault::Storage("Database worker stopped".into()));
                }
            }
        }
        receive
            .await
            .map_err(|error| Fault::Storage(error.into()))?
    }
}

#[cfg(test)]
mod tests;
