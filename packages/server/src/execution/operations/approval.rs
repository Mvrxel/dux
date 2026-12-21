use super::{
    Runner,
    catalog::{Access::*, Spec},
};
use serde_json::Value;

impl Runner<'_> {
    pub(super) fn approval_detail(
        &self,
        name: &str,
        args: &[Value],
        spec: Option<&Spec>,
        readonly: bool,
    ) -> Result<Option<String>, String> {
        Ok(match spec.map(|op| &op.access) {
            Some(Read) => None,
            _ if readonly => return Err("Plugins can only read project files".into()),
            Some(Local) => None,
            Some(Approval(warning)) => {
                let text = serde_json::to_string_pretty(args).map_err(|e| e.to_string())?;
                if text.len() > 32 * 1024
                    || text
                        .chars()
                        .any(|c| matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
                {
                    return Err("Operation too large or uses hidden direction controls".into());
                }
                Some(format!("{name}{warning}\n{text}"))
            }
            None if self.host.code.plugins.operations.contains_key(name) => None,
            None => return Err("Unknown operation".into()),
        })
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
