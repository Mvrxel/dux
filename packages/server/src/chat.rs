use crate::{
    Engine, Fault, Host, Result,
    engine::chat::{Command, Generation, Progress},
};
use axum::{
    Json,
    extract::{Path, State},
};
use dux_agent::{Action, Context, Input, ModelRequest};
use dux_protocol::{Control, Prompt, Run, RunId, Steer, Usage};
use futures_util::future::BoxFuture;
use std::time::Duration;
use tokio::sync::mpsc;

pub(crate) trait ModelProvider: Send + Sync {
    fn stream<'a>(
        &'a self,
        model: &'a str,
        request: &'a ModelRequest,
        output: mpsc::Sender<String>,
    ) -> BoxFuture<'a, Result<Option<Usage>>>;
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
    async fn submit(
        &self,
        command: impl FnOnce(&mut Engine) -> Result<(Run, Option<Generation>)> + Send + 'static,
    ) -> Result<Json<Run>> {
        let runtime = tokio::runtime::Handle::current();
        let host = self.clone();
        // Dispatch in the same worker job as admission, even if the submitting client is gone.
        self.change(move |engine| {
            let (run, next) = command(engine)?;
            if let Some(job) = next {
                let handle = runtime.spawn(host.generate(job));
                if let Some(old) = engine.streams.insert(run.id, handle.abort_handle()) {
                    old.abort();
                }
            }
            Ok(run)
        })
        .await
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

    async fn generate(self, job: Generation) {
        let mut shutdown = self.shutdown.subscribe();
        let work = async {
            let request = self.prepare(&job).await?;
            let (tx, mut rx) = mpsc::channel::<String>(32);
            let host = &self;
            let active = &job;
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
            let usage = result?;
            match self
                .agent
                .next(Input::Generated(&answer))
                .map_err(|e| Fault::Invalid(e.0))?
            {
                Action::Finish => Ok(usage),
                Action::Generate(_) => Err(Fault::Invalid("Unexpected second model call.")),
            }
        };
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

    async fn persist(&self, job: &Generation, update: Progress) -> Result<()> {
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
