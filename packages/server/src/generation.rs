mod respond;
pub(crate) mod steps;
use crate::{
    Engine, Fault, Host, Result,
    engine::chat::{Command, Generation, Progress, UNREAD},
};
use axum::{
    Json,
    extract::{Path, State},
};
use dux_agent::{CodeCall, ModelRequest};
use dux_protocol::{Control, Prompt, Run, RunId, Steer, Usage};
use futures_util::future::BoxFuture;
use serde_json::Value;
use std::time::Duration;
use tokio::sync::mpsc;

pub(crate) struct Completion {
    pub usage: Option<Usage>,
    pub items: Vec<Value>,
    pub calls: Vec<CodeCall>,
}

/// What a provider returns when it refuses the request itself.
pub(crate) const REFUSED: &str = "Request rejected. Check your model with /models.";

pub(crate) trait ModelProvider: Send + Sync {
    fn account(&self) -> BoxFuture<'_, Result<dux_protocol::AccountState>>;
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
                    if e.expire_proposals()? {
                        changed.send_replace(());
                    }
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

    async fn generate(self, mut job: Generation) {
        let mut shutdown = self.shutdown.subscribe();
        loop {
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
            let (decision, usage) = match &update {
                Progress::Directive(_, usage) | Progress::Proposal(_, usage) => (true, *usage),
                Progress::Completed(usage) => (false, *usage),
                _ => (false, None),
            };
            let Err(error) = self.persist(&job, update).await else {
                return;
            };
            let failed = if matches!(error, Fault::Conflict(UNREAD)) {
                let scope = job.scope();
                match self
                    .insist(move |engine| engine.reopen(scope, usage, decision))
                    .await
                {
                    Ok(next) => {
                        self.changed.send_replace(());
                        job = next;
                        continue;
                    }
                    Err(error) => {
                        eprintln!("Could not continue with new instructions: {error:?}");
                        Some("Could not continue with your instructions.")
                    }
                }
            } else {
                eprintln!("Could not finish generation: {error:?}");
                decision.then_some("Task decision refused. Inspect required work.")
            };
            if let Some(reason) = failed
                && let Err(failure) = self.persist(&job, Progress::Failed(reason)).await
            {
                eprintln!("Could not record the failure: {failure:?}")
            }
            return;
        }
    }

    pub(crate) async fn persist(&self, job: &Generation, update: Progress) -> Result<()> {
        let (id, attempt, space) = (job.id, job.attempt, job.space);
        let partial = matches!(update, Progress::Text(_));
        let (text, changed) = (self.text.clone(), self.changed.clone());
        self.insist(move |engine| {
            engine.progress(id, attempt, update)?;
            if partial {
                match text.send(space) {
                    Ok(_) | Err(tokio::sync::broadcast::error::SendError(_)) => {}
                }
            } else {
                changed.send_replace(());
            }
            Ok(())
        })
        .await
    }

    /// Waits for room when client requests fill the engine's queue. A step that already
    /// happened must not be lost, and the wait slows the provider down.
    pub(crate) async fn insist<T: Send + 'static>(
        &self,
        execute: impl FnOnce(&mut Engine) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let (send, receive) = tokio::sync::oneshot::channel();
        let mut job: crate::Job<Engine> = Box::new(move |engine| {
            if send.send(execute(engine)).is_err() {
                eprintln!("Generation stopped during a write");
            }
        });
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
