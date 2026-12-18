use dux_client::Client;
use dux_protocol::{Execute, Program, RunId, Save};

pub(super) fn accepts(value: &str) -> bool {
    matches!(
        value.split_whitespace().next(),
        Some("/scripts" | "/calls" | "/save" | "/run" | "/publish" | "/runs")
    )
}

pub(super) fn perform(
    client: &Client,
    space: i64,
    run: Option<RunId>,
    text: &str,
) -> Result<String, Box<dyn std::error::Error + Send + Sync>> {
    let code = client.code(space);
    let mut args = text.split_whitespace();
    let command = args.next();
    let current = || run.ok_or("Select a run first.");
    match command {
        Some("/scripts") => {
            let refs = code.scripts()?;
            Ok(format!(
                "Use /run REF or /publish NAME@VERSION.\n\n{}",
                refs.join("\n")
            ))
        }
        Some("/runs") => {
            let ids = code.runs()?;
            Ok(format!(
                "Use /focus ID to inspect a run.\n\n{}",
                ids.iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join("  ")
            ))
        }
        Some("/calls") => {
            let calls = code.calls(current()?)?;
            let mut lines = vec!["Use /save NAME [CALL_ID] to save a successful call.".to_owned()];
            for call in calls {
                let source: String = call
                    .source
                    .chars()
                    .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
                    .collect();
                let operations = call
                    .operations
                    .iter()
                    .map(|op| format!("{} · {}", op.name, op.state))
                    .collect::<Vec<_>>()
                    .join("\n");
                lines.push(format!(
                    "{} · {}\n{}\n{operations}\n{}",
                    call.id,
                    call.state,
                    source,
                    call.result.map(|v| v.to_string()).unwrap_or_default()
                ));
            }
            Ok(lines.join("\n\n"))
        }
        Some("/save") => {
            let name = args.next().ok_or("Use /save NAME [CALL_ID]")?.to_owned();
            let from = if let Some(id) = args.next() {
                id.parse()?
            } else {
                code.calls(current()?)?
                    .iter()
                    .find(|call| call.state == "completed" && call.parent.is_none())
                    .ok_or("No successful call in this run.")?
                    .id
            };
            Ok(format!("Saved {}", code.save(&Save { name, from })?))
        }
        Some("/run") => {
            let script = args.next().ok_or("Use /run REF [JSON]")?.to_owned();
            let input = text
                .strip_prefix("/run")
                .and_then(|s| s.trim_start().strip_prefix(&script))
                .ok_or("Use /run REF [JSON]")?
                .trim();
            let input = if input.is_empty() {
                serde_json::json!({})
            } else {
                serde_json::from_str(input)?
            };
            let run = code.execute(&Execute::new(Program::Run { script }, input))?;
            Ok(format!(
                "Started #{}. Use /focus {} to inspect.",
                run.id, run.id
            ))
        }
        Some("/publish") => Ok(format!(
            "Published {}",
            code.publish(args.next().ok_or("Use /publish NAME@VERSION")?)?
        )),
        _ => Err("Unknown Code Mode command".into()),
    }
}
