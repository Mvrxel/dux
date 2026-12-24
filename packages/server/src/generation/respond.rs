//! Builds the model request and publishes only the public parts of a turn.

use super::{Generation, Progress, REFUSED, steps};
use crate::engine::chat::Part;
use crate::{Fault, Host, Result, execution::Trail};
use dux_agent::{Action, Context, Input, ModelRequest, transcript};
use dux_protocol::Usage;
use serde_json::{Value, json};
use std::time::Duration;
use tokio::{sync::mpsc, time::Instant};

/// Model steps and code calls in one attempt. Editing, testing and fixing takes more turns than
/// answering, and either way an attempt has an end.
const ANSWER_LIMITS: (usize, usize) = (12, 16);
const WORK_LIMITS: (usize, usize) = (40, 64);
const LAST_STEPS: usize = 3;
const BATCH_WINDOW: Duration = Duration::from_millis(40);

async fn next_batch(rx: &mut mpsc::Receiver<String>, idle_at: Instant) -> Option<String> {
    let mut text = rx.recv().await?;
    let now = Instant::now();
    // At the start of a burst, take only text already queued. Never wait for more.
    while text.len() < 4096 {
        let delta = if now >= idle_at {
            rx.try_recv().ok()
        } else {
            tokio::time::timeout_at(now + BATCH_WINDOW, rx.recv())
                .await
                .ok()
                .flatten()
        };
        let Some(delta) = delta else { break };
        text.push_str(&delta);
    }
    Some(text)
}

impl Host {
    /// Returns the request, and the context to show unless the model has just seen the same.
    async fn prepare(&self, job: &Generation) -> Result<(ModelRequest, Option<Value>)> {
        let directory = job.directory.clone();
        let names = job.skills.clone();
        let project = if let Some(directory) = directory {
            tokio::task::spawn_blocking(move || crate::project::load(&directory, &names))
                .await
                .map_err(|e| Fault::Storage(e.into()))??
        } else {
            crate::project::Project {
                instructions: None,
                skills: Vec::new(),
            }
        };
        let mut board = job.board.clone();
        let text = job.current.last().ok_or(Fault::Missing)?.text.as_str();
        if !self.code.rank(text, &mut board).await {
            self.persist(
                job,
                Progress::Context("Ranking hook failed. Using built-in evidence.".into()),
            )
            .await?;
        }
        let role = (job.part == Part::Worker && board.get("task").is_some()).then(|| {
            if job.coordinates() {
                dux_agent::COORDINATOR
            } else {
                dux_agent::WORKER
            }
        });
        let talks = job.part == Part::Responder;
        let board = (!board.is_null()).then(|| board.to_string());
        let input = Context {
            space: job.space,
            project: project.instructions.as_deref(),
            skills: &project.skills,
            history: &job.history,
            current: &job.current,
            board: board.as_deref(),
            budget_bytes: (64 * 1024usize)
                .saturating_sub(job.robot.as_ref().map_or(0, |m| m.text.len())),
        };
        let Action::Generate(mut request) = self
            .agent
            .next(match job.part {
                Part::Responder => Input::Respond(input),
                Part::Worker => Input::Work(input),
            })
            .map_err(|e| Fault::Invalid(e.0))?
        else {
            return Err(Fault::Invalid("Agent did not request a response."));
        };
        if let Some(robot) = &job.robot {
            request.messages.insert(0, robot.clone());
        }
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
        if job.personal {
            request
                .instructions
                .push_str(&dux_agent::folder(job.directory.as_deref(), talks));
        }
        if talks && job.personal && !job.report && !job.auto && job.directory.is_none() {
            if !request.guidance.is_empty() {
                request.guidance.push_str("\n\n");
            }
            request.guidance.push_str(dux_agent::PROPOSALS);
        }
        if let Some(prompt) = role {
            request.instructions.push_str("\n\n");
            request.instructions.push_str(prompt);
        }
        if job.directory.is_some() && job.coordinates() {
            request.instructions.push_str("\n\n");
            request.instructions.push_str(dux_agent::AUTOMATIONS);
        }
        Ok((
            request,
            board.map(|board| transcript::context(&board, talks)),
        ))
    }

    pub(super) async fn respond(&self, job: &Generation) -> Result<Progress> {
        if job.execute.is_some() {
            let mut trail = Trail::default();
            let result = self.run_code(job, None, None, &mut trail).await?;
            if let Some(action) = directive(&result, trail.usage)? {
                return Ok(action);
            }
            self.persist(job, Progress::Text(result.to_string()))
                .await?;
            return Ok(Progress::Completed(trail.usage));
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
            let reply = crate::execution::process::codex(
                job.directory.as_deref().ok_or(Fault::Missing)?,
                &task,
            )
            .await
            .map_err(|error| {
                eprintln!("Agent process failed: {error}");
                Fault::Provider("Could not run the external agent")
            })?;
            self.persist(job, Progress::Text(reply)).await?;
            return Ok(Progress::Completed(None));
        }
        let (mut request, context) = self.prepare(job).await?;
        let mut usage = job.usage;
        request.continuation.clone_from(&job.transcript);
        // Saved like a step, so work that continues later begins the same way.
        if let Some(context) = context
            && transcript::is_news(&request.continuation, &context)
        {
            self.persist(job, Progress::Step(vec![context.clone()]))
                .await?;
            request.continuation.push(context);
        }
        transcript::fit(&mut request.continuation);
        let talks = job.part == Part::Responder;
        let continuing = talks
            && job.personal
            && !job.report
            && self.continue_turn(job, &mut request, &mut usage).await?;
        // Reasoning from an earlier attempt can expire. The rest of the steps still count.
        let mut stale = !job.transcript.is_empty();
        let mut ids = transcript::calls(&job.transcript)
            .map(str::to_owned)
            .collect::<std::collections::BTreeSet<_>>();
        let mut made = 0usize;
        let mut trail = Trail::resumed(&job.transcript);
        let (steps, calls) = if job.part == Part::Worker && job.directory.is_some() {
            WORK_LIMITS
        } else {
            ANSWER_LIMITS
        };
        for step in 0..steps {
            if step + LAST_STEPS == steps {
                request.continuation.push(transcript::note(format!("Note from dux: {LAST_STEPS} model steps remain in this attempt. Finish now and report what is done and what is left.")));
            }
            let scope = job.scope();
            let arrived = self.insist(move |e| e.arrivals(scope)).await?;
            if !arrived.is_empty() {
                self.changed.send_replace(());
            }
            request.continuation.extend(arrived);
            // A report has no live preview, so its answer appears whole.
            let private =
                job.coordinates() || job.report || job.opened || continuing || !ids.is_empty();
            let (tx, mut rx) = mpsc::channel::<String>(32);
            let host = self;
            let active = job;
            let flush = async move {
                let mut answer = String::new();
                let mut idle_at = Instant::now();
                while let Some(text) = next_batch(&mut rx, idle_at).await {
                    answer.push_str(&text);
                    if answer.len() > crate::engine::chat::MAX_ANSWER {
                        return Err(Fault::Provider("Response too long"));
                    }
                    if !private {
                        host.persist(active, Progress::Text(text)).await?;
                    }
                    idle_at = Instant::now() + BATCH_WINDOW;
                }
                Ok::<String, Fault>(answer)
            };
            let permit = self
                .model_slots
                .acquire()
                .await
                .map_err(|_closed| Fault::Busy)?;
            let (result, saved) =
                tokio::join!(self.provider.stream(&job.model, &request, tx), flush);
            drop(permit);
            let answer = saved?;
            let completion = match result {
                Err(Fault::Provider(REFUSED))
                    if stale && transcript::drop_reasoning(&mut request.continuation) =>
                {
                    stale = false;
                    continue;
                }
                result => result?,
            };
            stale = false;
            steps::include_usage(&mut usage, completion.usage);
            made = made.saturating_add(completion.calls.len());
            if completion.calls.iter().any(|c| !ids.insert(c.id.clone())) || made > calls {
                return Err(Fault::Provider("Duplicate or excessive code calls"));
            }
            if completion.calls.is_empty() {
                let said = if completion.items.is_empty() {
                    vec![transcript::said(&answer)]
                } else {
                    completion.items
                };
                self.persist(job, Progress::Step(said)).await?;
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
            if talks && !private && !answer.trim().is_empty() {
                self.persist(job, Progress::Opening).await?;
            }
            self.persist(job, Progress::Step(completion.items.clone()))
                .await?;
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
                    .run_code(
                        job,
                        Some((call.id.clone(), call.source)),
                        Some(&request),
                        &mut trail,
                    )
                    .await?;
                steps::include_usage(&mut usage, trail.usage.take());
                if talks
                    && !job.auto
                    && let Some(step) = output.pointer("/value/$propose")
                {
                    let step = serde_json::from_value(step.clone())
                        .map_err(|_invalid| Fault::Invalid("Invalid proposed operation"))?;
                    return Ok(Progress::Proposal(step, usage));
                }
                // A responder owns no work, so it can only answer.
                if let Some(value) = output.get("value")
                    && (!talks || value.pointer("/$dux/kind") == Some(&json!("reply")))
                    && let Some(action) = directive(value, usage)?
                {
                    return Ok(action);
                }
                request
                    .continuation
                    .push(transcript::output(&call.id, &output));
            }
            transcript::fit(&mut request.continuation);
            if transcript::size(&request.continuation) > transcript::LIMIT {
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
mod tests {
    use super::{Instant, mpsc, next_batch};
    use futures_util::FutureExt;
    use std::{pin::pin, time::Duration};

    #[tokio::test]
    async fn resumed_text_is_ready_without_waiting_for_another_delta() {
        let (tx, mut rx) = mpsc::channel(3);
        tx.try_send(String::from("Hi")).expect("queue first text");
        tx.try_send(String::from("!")).expect("queue punctuation");
        let idle_at = Instant::now();
        assert_eq!(
            next_batch(&mut rx, idle_at).now_or_never(),
            Some(Some(String::from("Hi!")))
        );

        tx.try_send(String::from(" again"))
            .expect("queue more text");
        let mut batch = pin!(next_batch(&mut rx, Instant::now() + Duration::from_secs(1)));
        assert!(batch.as_mut().now_or_never().is_none());
        tx.try_send(String::from(".")).expect("queue final text");
        drop(tx);
        assert_eq!(batch.await.as_deref(), Some(" again."));
    }

    #[tokio::test]
    async fn full_batches_leave_later_text_for_the_next_read() {
        let (tx, mut rx) = mpsc::channel(2);
        let full = "é".repeat(2048);
        tx.try_send(full.clone()).expect("queue full batch");
        tx.try_send(String::from("tail")).expect("queue tail");
        let active = Instant::now() + Duration::from_secs(1);
        assert_eq!(next_batch(&mut rx, active).now_or_never(), Some(Some(full)));
        assert_eq!(
            next_batch(&mut rx, Instant::now()).now_or_never(),
            Some(Some(String::from("tail")))
        );
        drop(tx);
        assert_eq!(next_batch(&mut rx, active).await, None);
    }
}
