use crate::{
    Engine, Fault, Host, Result,
    engine::chat::{Generation, Progress},
};
use axum::{
    Json,
    extract::{Path, State},
};
use dux_protocol::{Prompt, Run};
use futures_util::future::BoxFuture;
use std::time::Duration;
use tokio::sync::mpsc;

pub(crate) trait ModelProvider: Send + Sync {
    fn stream<'a>(
        &'a self,
        request: &'a Generation,
        output: mpsc::Sender<String>,
    ) -> BoxFuture<'a, Result<()>>;
}

pub(super) async fn send(
    State(host): State<Host>,
    Path(space): Path<i64>,
    Json(input): Json<Prompt>,
) -> Result<Json<Run>> {
    host.submit(move |engine| engine.prompt(space, input)).await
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

    async fn generate(self, job: Generation) {
        let mut shutdown = self.shutdown.subscribe();
        let work = async {
            let (tx, mut rx) = mpsc::channel::<String>(32);
            let flush = async {
                while let Some(mut text) = rx.recv().await {
                    let until = tokio::time::Instant::now() + Duration::from_millis(40);
                    while text.len() < 4096 {
                        let Ok(Some(delta)) = tokio::time::timeout_at(until, rx.recv()).await
                        else {
                            break;
                        };
                        text.push_str(&delta);
                    }
                    self.persist(&job, Progress::Text(text)).await?;
                }
                Ok::<(), Fault>(())
            };
            let (result, saved) = tokio::join!(self.provider.stream(&job, tx), flush);
            saved.and(result)
        };
        let result = tokio::select! {
            biased;
            _ = shutdown.wait_for(|stop| *stop) => return,
            result = work => result,
        };
        let update = match result {
            Ok(()) => Progress::Completed,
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
