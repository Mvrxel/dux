//! Builds the model request and publishes only the public parts of a turn.

use super::{Generation, Progress, REFUSED, steps};
use crate::engine::chat::Part;
use crate::{Fault, Host, Result, execution::Trail};
use dux_agent::{Action, Context, Input, ModelRequest, transcript};
use dux_protocol::Usage;
use serde_json::{Value, json};
use std::time::Duration;
use tokio::sync::mpsc;

/// Model steps and code calls in one attempt. Editing, testing and fixing takes more turns than
/// answering, and either way an attempt has an end.
const ANSWER_LIMITS: (usize, usize) = (12, 16);
const WORK_LIMITS: (usize, usize) = (40, 64);
const LAST_STEPS: usize = 3;

impl Host {
    async fn prepare(&self, job: &Generation) -> Result<ModelRequest> {
        let directory = job
            .directory
            .clone()
            .filter(|_| job.part != Part::Announcer);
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
        let coordination = job.part == Part::Worker && board.get("task").is_some();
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
            .next(match job.part {
                Part::Announcer => Input::Announce(input),
                Part::Conversation => Input::Personal(input),
                Part::Responder => Input::Respond(input),
                Part::Worker => Input::Prompt(input),
            })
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
        if job.personal && job.part != Part::Announcer {
            request
                .instructions
                .push_str(&dux_agent::folder(job.directory.as_deref()));
        }
        if job.part == Part::Conversation && job.directory.is_some() {
            request.instructions.push_str("\n\n");
            request.instructions.push_str(dux_agent::FILES);
        }
        if job.part == Part::Conversation && !job.auto && job.directory.is_none() {
            request.instructions.push_str("\n\n");
            request.instructions.push_str(dux_agent::PROPOSALS);
        }
        if coordination {
            request.instructions.push('\n');
            request.instructions.push_str(dux_agent::ORCHESTRATION);
        }
        let leads = coordination && board.pointer("/task/coordinator") == Some(&json!(job.id));
        if job.directory.is_some() && (leads || job.part == Part::Conversation) {
            request.instructions.push_str("\n\n");
            request.instructions.push_str(dux_agent::AUTOMATIONS);
        }
        Ok(request)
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
        let mut request = self.prepare(job).await?;
        if job.part == Part::Announcer {
            let (answer, usage) = self.private_model(&job.model, &request).await?;
            self.persist(job, Progress::Text(answer)).await?;
            return Ok(Progress::Completed(usage));
        }
        let mut usage = job.usage;
        request.continuation.clone_from(&job.transcript);
        transcript::fit(&mut request.continuation);
        let continuing = job.part == Part::Conversation
            && self.continue_turn(job, &mut request, &mut usage).await?;
        // Reasoning from an earlier attempt can expire. The rest of the steps still count.
        let mut stale = !job.transcript.is_empty();
        let mut ids = transcript::calls(&job.transcript)
            .map(str::to_owned)
            .collect::<std::collections::BTreeSet<_>>();
        let mut made = 0usize;
        let mut trail = Trail::resumed(&job.transcript);
        let (steps, calls) =
            if matches!(job.part, Part::Worker | Part::Conversation) && job.directory.is_some() {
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
            let private = job
                .board
                .get("task")
                .is_some_and(|t| t.get("coordinator") == Some(&json!(job.id)))
                || job.opened
                || continuing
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
            if job.part == Part::Conversation && !private && !answer.trim().is_empty() {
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
                if job.part == Part::Conversation
                    && !job.auto
                    && let Some(step) = output.pointer("/value/$propose")
                {
                    let step = serde_json::from_value(step.clone())
                        .map_err(|_invalid| Fault::Invalid("Invalid proposed operation"))?;
                    return Ok(Progress::Proposal(step, usage));
                }
                // A conversation can pause for its helpers. Only the model's own text answers it.
                if let Some(value) = output.get("value")
                    && (job.part != Part::Conversation
                        || value.pointer("/$dux/kind") == Some(&json!("wait")))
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
