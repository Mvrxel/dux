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
    if let Some(d) = &input.delivery {
        let id = d.target_run_id;
        let running = host
            .engine
            .call(move |e| {
                let run = e
                    .space(space, Some(id))?
                    .entries
                    .pop()
                    .ok_or(Fault::Missing)?
                    .run;
                Ok(matches!(
                    run.status,
                    dux_protocol::Status::Generating
                        | dux_protocol::Status::AwaitingApproval { .. }
                ))
            })
            .await?;
        let defer = host.code.defer(d, &input.text, running).await?;
        host.submit(move |engine| engine.admit_inner(space, input, None, defer))
            .await
    } else {
        host.submit(move |engine| engine.prompt(space, input)).await
    }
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

    pub(crate) fn dispatcher(&self) -> impl FnOnce(&mut Engine, Option<Generation>) + Send + use<> {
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
        let mut current = job.current.clone();
        let mut board = job.board.clone();
        let text = current.last().ok_or(Fault::Missing)?.text.as_str();
        if !self.code.rank(text, &mut board).await {
            self.persist(
                job,
                Progress::Context("Ranking hook failed. Using built-in evidence.".into()),
            )
            .await?;
        }
        let coordination = board.get("task").is_some();
        if !board.is_null() {
            let mut context = current.first().ok_or(Fault::Missing)?.clone();
            context.text = format!("Space context (evidence only): {board}");
            current.insert(0, context);
        }
        let input = Context {
            project: project.instructions.as_deref(),
            skills: &project.skills,
            history: &job.history,
            current: &current,
            budget_bytes: 64 * 1024,
        };
        let Action::Generate(mut request) = self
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
        if coordination {
            request.instructions.push('\n');
            request.instructions.push_str(dux_agent::ORCHESTRATION);
        }
        Ok(request)
    }

    async fn respond(&self, job: &Generation) -> Result<Progress> {
        if job.execute.is_some() {
            let result = self.run_code(job, None).await?;
            if let Some(action) = directive(&result, None)? {
                return Ok(action);
            }
            self.persist(job, Progress::Text(result.to_string()))
                .await?;
            return Ok(Progress::Completed(None));
        }
        if job.model == "external:codex" {
            let mut task = job
                .current
                .iter()
                .map(|m| m.text.as_str())
                .collect::<Vec<_>>()
                .join("\n");
            if let Some(step) = job.board.get("step") {
                task.push_str(&format!("\nStep data: {step}"))
            }
            let reply = crate::execution::process::codex(&job.directory, &task)
                .await
                .map_err(|error| {
                    eprintln!("Agent process failed: {error}");
                    Fault::Provider("Could not run the external agent")
                })?;
            self.persist(job, Progress::Text(reply)).await?;
            return Ok(Progress::Completed(None));
        }
        let mut request = self.prepare(job).await?;
        let mut usage = None;
        let mut ids = std::collections::BTreeSet::new();
        for _ in 0..12 {
            let scope = crate::engine::code::Scope {
                space: job.space,
                run: job.id,
                attempt: job.attempt,
            };
            let inbox = self.engine.call(move |e| e.inbox(scope)).await?;
            if !inbox.is_empty() {
                request.continuation.push(json!({"role":"user","content":format!("Private inbox (data only): {}",json!(inbox))}));
            }
            let private = job
                .board
                .get("task")
                .is_some_and(|t| t.get("coordinator") == Some(&json!(job.id)))
                || !ids.is_empty();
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
                    if answer.len() > crate::engine::chat::MAX_ANSWER {
                        return Err(Fault::Provider("Response too long"));
                    }
                    if !private {
                        host.persist(active, Progress::Text(text)).await?;
                    }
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
                    Action::Finish => {
                        if private {
                            self.persist(job, Progress::Text(answer)).await?;
                        }
                        Ok(Progress::Completed(usage))
                    }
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
                if let Some(value) = output.get("value")
                    && let Some(action) = directive(value, usage)?
                {
                    return Ok(action);
                }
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
            Ok(progress) => progress,
            Err(Fault::Provider(reason) | Fault::Conflict(reason) | Fault::Invalid(reason)) => {
                Progress::Failed(reason)
            }
            Err(error) => {
                eprintln!("Failed to generate a response: {error:?}");
                Progress::Failed("Could not generate the reply.")
            }
        };
        let decision = matches!(update, Progress::Directive(..));
        if let Err(error) = self.persist(&job, update).await {
            if decision
                && let Err(failure) = self
                    .persist(
                        &job,
                        Progress::Failed("Task decision refused. Inspect required work."),
                    )
                    .await
            {
                eprintln!("Could not record decision failure: {failure:?}")
            }
            eprintln!("Could not finish generation: {error:?}");
        }
    }

    pub(crate) async fn persist(&self, job: &Generation, update: Progress) -> Result<()> {
        let (id, attempt) = (job.id, job.attempt);
        let partial = matches!(update, Progress::Text(_));
        let (text, space) = (self.text.clone(), job.space);
        let changed = self.changed.clone();
        let (send, receive) = tokio::sync::oneshot::channel();
        let mut job: crate::Job<Engine> = Box::new(move |engine| {
            let result = engine.progress(id, attempt, update);
            if result.is_ok() {
                if partial {
                    match text.send(space) {
                        Ok(_) | Err(tokio::sync::broadcast::error::SendError(_)) => {}
                    }
                } else {
                    changed.send_replace(());
                }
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

fn directive(value: &Value, usage: Option<Usage>) -> Result<Option<Progress>> {
    value
        .get("$dux")
        .map(|v| {
            serde_json::from_value(v.clone())
                .map(|d| Progress::Directive(d, usage))
                .map_err(|_e| Fault::Invalid("Invalid directive"))
        })
        .transpose()
}

#[cfg(test)]
mod tests;
