use super::{
    Runner,
    catalog::{Access::*, Spec},
};
use serde_json::Value;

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

/// Text to approve, or why it cannot be shown. The reason only matters when the user is asked.
pub(super) type Detail = Result<String, &'static str>;

/// What the user reads before deciding. It must show the whole effect or refuse to ask.
fn detail(name: &str, warning: &str, body: &str) -> Detail {
    let hidden = |c| matches!(c, '\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}');
    let text = visible(body);
    if text.len() > LIMIT || body.contains(hidden) {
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
    /// Returns the text to approve and the arguments to run once it is approved.
    pub(super) async fn approval(
        &self,
        name: &str,
        args: Vec<Value>,
        spec: Option<&Spec>,
        readonly: bool,
    ) -> Result<(Option<Detail>, Vec<Value>), String> {
        Ok(match spec {
            Some(Spec { access: Read, .. }) => (None, args),
            _ if readonly => return Err("Plugins can only read project files".into()),
            Some(Spec { access: Local, .. }) => (None, args),
            Some(Spec {
                access: Approval(warning),
                handler,
                ..
            }) => match self.preview(*handler, &args).await? {
                Some((body, args)) => (Some(detail(name, warning, &body)), args),
                None => (Some(detail(name, warning, &body(name, &args)?)), args),
            },
            None if self.host.code.plugins.operations.contains_key(name) => (None, args),
            None => return Err("Unknown operation".into()),
        })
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
    use serde_json::json;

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
