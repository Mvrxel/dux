use super::{
    super::{Output, message},
    Runner,
    catalog::{Access::*, Spec},
};
use crate::{
    engine::review::{Background, Effect},
    generation::steps::include_usage,
};
use dux_agent::{
    ModelRequest,
    review::{self, Verdict},
};
use dux_protocol::{Message, Role};
use serde_json::{Value, json};
use std::time::Duration;
use uuid::Uuid;

/// How long one safety check may take, including the wait for a free model slot.
const CHECK: Duration = Duration::from_secs(45);
/// Operations remembered as evidence for later checks in the same run.
const REMEMBERED: usize = 64;

impl Runner<'_> {
    /// Describes an operation that needs admission, or nothing when it has no effect.
    pub(super) fn effect(
        &self,
        name: &str,
        args: &[Value],
        spec: Option<&Spec>,
        readonly: bool,
    ) -> Result<Option<Effect>, String> {
        Ok(match spec.map(|op| &op.access) {
            Some(Read) => None,
            _ if readonly => return Err("Plugins can only read project files".into()),
            Some(Local) => None,
            Some(Approval(warning)) => {
                let text = serde_json::to_string_pretty(args).map_err(|e| e.to_string())?;
                if text.len() > 32 * 1024 || text.chars().any(dux_agent::directional) {
                    return Err("Operation too large or uses hidden direction controls".into());
                }
                Some(Effect {
                    detail: format!("{name}{warning}\n{text}"),
                    routine: review::routine(name, args),
                })
            }
            None if self.host.code.plugins.operations.contains_key(name) => None,
            None => return Err("Unknown operation".into()),
        })
    }

    /// Keeps what an operation did, so a later check can see where its input came from.
    pub(super) fn remember(&mut self, name: &str, args: &[Value], result: &Output) {
        let output = match result {
            Ok(value) => value.clone(),
            Err(error) => json!({"error":error}),
        };
        let entry = json!({"operation":name,"input":args,"output":output});
        if self.trail.seen.len() >= REMEMBERED {
            self.trail.seen.pop_front();
        }
        self.trail
            .seen
            .push_back(review::clip(&entry.to_string(), review::EXCERPT).into_owned());
    }

    /// Asks a model about an effect. Returns what the user should know before deciding, or
    /// nothing when the effect can run. A second answer confirms a concern or replaces a
    /// failed one, so only a clear answer lets an effect run.
    pub(super) async fn check(
        &mut self,
        name: &str,
        args: &[Value],
    ) -> Result<Option<String>, String> {
        let scope = self.scope;
        let Background { model, said } = self
            .host
            .engine
            .call(move |e| e.background(scope))
            .await
            .map_err(message)?;
        let model = if self.model.is_empty() {
            model.as_str()
        } else {
            self.model
        };
        let mut evidence = Vec::new();
        if let Some(request) = self.request {
            let read = request.messages.iter().map(|m| m.text.as_str());
            let inbox = request
                .continuation
                .iter()
                .filter(|item| item.get("role") == Some(&json!("user")))
                .filter_map(|item| item.get("content").and_then(Value::as_str));
            evidence.extend(
                read.chain(inbox)
                    .filter(|text| !said.iter().any(|own| own == text))
                    .map(str::to_owned),
            );
        }
        evidence.extend(self.trail.seen.iter().cloned());
        let folder = self.workspace.as_ref().map(|w| w.root.as_path());
        let brief = review::brief(name, args, folder, &said, &evidence);
        let request = ModelRequest {
            effort: "low",
            tools: dux_agent::Tools::None,
            instructions: review::INSTRUCTIONS.into(),
            messages: vec![Message {
                id: Uuid::new_v4(),
                run_id: scope.run,
                reply_to: None,
                role: Role::User,
                text: brief.clone(),
            }],
            continuation: vec![],
        };
        let mut concern = None;
        for _ in 0..2 {
            let answer = tokio::time::timeout(CHECK, self.host.private_model(model, &request));
            match answer.await {
                Ok(Ok((text, usage))) => {
                    include_usage(&mut self.trail.usage, usage);
                    match review::verdict(&text, &brief) {
                        Some(Verdict::Clear) => return Ok(None),
                        Some(Verdict::Caution(text)) => concern = concern.or(Some(text)),
                        None => eprintln!("Safety check gave an unreadable answer"),
                    }
                }
                Ok(Err(error)) => eprintln!("Safety check failed: {error:?}"),
                Err(_elapsed) => eprintln!("Safety check timed out"),
            }
        }
        Ok(Some(concern.unwrap_or_else(|| review::UNFINISHED.into())))
    }
}

pub(super) fn label(name: &str, args: &[Value]) -> String {
    if matches!(
        name,
        "fs.read"
            | "fs.patch"
            | "fs.glob"
            | "fs.search"
            | "shell.exec"
            | "scripts.run"
            | "skills.load"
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
        name.to_owned()
    }
}
