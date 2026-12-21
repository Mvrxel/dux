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

const LIMIT: usize = 32 * 1024;

/// Keeps line breaks and tabs and spells out anything else a client could not show.
fn visible(text: &str) -> String {
    let mut result = String::with_capacity(text.len());
    for c in text.chars() {
        if (c.is_control() && !matches!(c, '\n' | '\t'))
            || matches!(
                c,
                '\u{200b}'..='\u{200f}' | '\u{2028}' | '\u{2029}' | '\u{2060}' | '\u{feff}'
            )
        {
            result.extend(c.escape_unicode());
        } else {
            result.push(c);
        }
    }
    result
}

/// What the user reads before deciding. It must show the whole effect or refuse to ask.
fn detail(name: &str, warning: &str, body: &str) -> Result<String, &'static str> {
    let text = visible(body);
    if text.len() > LIMIT || body.contains(dux_agent::directional) {
        return Err("Operation too large or uses hidden direction controls");
    }
    Ok(format!("{name}{warning}\n{text}"))
}

fn body(name: &str, args: &[Value]) -> Result<String, String> {
    if name == "shell.exec"
        && let Some(command) = args.first().and_then(Value::as_str)
    {
        let mut text = format!("$ {}", command.replace('\n', "\n> "));
        if let Some(options) = args.get(1) {
            text.push_str(&format!("\nOptions: {options}"));
        }
        return Ok(text);
    }
    serde_json::to_string_pretty(args).map_err(|e| e.to_string())
}

impl Runner<'_> {
    /// Describes an operation that needs admission, or nothing when it has no effect. Also
    /// returns the arguments to run once it is admitted.
    pub(super) async fn effect(
        &self,
        name: &str,
        args: Vec<Value>,
        spec: Option<&Spec>,
        readonly: bool,
    ) -> Result<(Option<Effect>, Vec<Value>), String> {
        Ok(match spec {
            Some(Spec { access: Read, .. }) => (None, args),
            _ if readonly => return Err("Plugins can only read project files".into()),
            Some(Spec { access: Local, .. }) => (None, args),
            Some(Spec {
                access: Approval(warning),
                handler,
                ..
            }) => {
                let (body, args) = match self.preview(*handler, &args).await? {
                    Some(preview) => preview,
                    None => (body(name, &args)?, args),
                };
                let effect = Effect {
                    detail: detail(name, warning, &body),
                    routine: review::routine(name, &args),
                };
                (Some(effect), args)
            }
            None if self.host.code.plugins.operations.contains_key(name) => (None, args),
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
            | "fs.list"
            | "fs.edit"
            | "fs.write"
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_approval_cannot_hide_part_of_a_command() {
        let show = |command: &str| {
            body("shell.exec", &[json!(command), json!({"cwd":"src"})])
                .and_then(|text| detail("shell.exec", "", &text).map_err(Into::into))
        };
        assert_eq!(
            show("ls\r\u{1b}[2K\nrm -r x\u{200b}").as_deref(),
            Ok("shell.exec\n$ ls\\u{d}\\u{1b}[2K\n> rm -r x\\u{200b}\nOptions: {\"cwd\":\"src\"}")
        );
        assert!(show("echo \u{202e}cba").is_err());
        assert!(show(&"x".repeat(LIMIT)).is_err());
        assert!(show(&"\u{1b}".repeat(LIMIT / 4)).is_err());
    }
}
