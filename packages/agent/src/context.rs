use crate::Error;
use dux_protocol::Message;

const SYSTEM: &str = include_str!("prompt/system.md");

pub struct Skill {
    pub name: String,
    pub instructions: String,
}

pub struct Context<'a> {
    pub project: Option<&'a str>,
    pub skills: &'a [Skill],
    pub history: &'a [Vec<Message>],
    pub current: &'a [Message],
    pub budget_bytes: usize,
}

pub struct ModelRequest {
    pub instructions: String,
    pub messages: Vec<Message>,
    pub continuation: Vec<serde_json::Value>,
}

fn cost(messages: &[Message]) -> usize {
    messages
        .iter()
        .fold(0usize, |n, m| n.saturating_add(m.text.len()))
}

pub(super) fn build(ctx: Context<'_>) -> Result<ModelRequest, Error> {
    let mut instructions = SYSTEM.trim_end().to_owned();
    if let Some(project) = ctx.project {
        instructions.push_str("\n\n# AGENTS.md\n\n");
        instructions.push_str(project);
    }
    for skill in ctx.skills {
        instructions.push_str("\n\n# Skill ");
        instructions.push_str(&skill.name);
        instructions.push_str("\n\n");
        instructions.push_str(&skill.instructions);
    }
    let mut remaining = ctx
        .budget_bytes
        .checked_sub(instructions.len())
        .and_then(|n| n.checked_sub(cost(ctx.current)))
        .ok_or(Error(
            "Project instructions and current task exceed the context budget.",
        ))?;
    let mut selected = Vec::new();
    for turn in ctx.history.iter().rev() {
        let Some(left) = remaining.checked_sub(cost(turn)) else {
            break;
        };
        remaining = left;
        selected.push(turn);
    }
    let messages = selected
        .into_iter()
        .rev()
        .flatten()
        .chain(ctx.current)
        .cloned()
        .collect();
    Ok(ModelRequest {
        instructions,
        messages,
        continuation: Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Action, Agent, Dux, Input};
    use dux_protocol::{Role, RunId};
    use uuid::Uuid;

    fn message(text: &str) -> Message {
        Message {
            id: Uuid::nil(),
            run_id: RunId(1),
            reply_to: None,
            role: Role::User,
            text: text.into(),
        }
    }

    #[test]
    fn keeps_whole_recent_turns_and_always_reserves_the_current_task() {
        let history = [
            vec![message("old"), message("answer")],
            vec![message("new")],
        ];
        let current = [message("now")];
        let context = |budget_bytes| Context {
            project: None,
            skills: &[],
            history: &history,
            current: &current,
            budget_bytes,
        };
        let base = SYSTEM.trim_end().len();
        let request = build(context(base + 6)).expect("enough space");
        assert_eq!(request.messages, [message("new"), message("now")]);
        assert_eq!(request.instructions, SYSTEM.trim_end());
        assert!(Dux.next(Input::Prompt(context(base + 2))).is_err());
        assert!(matches!(
            Dux.next(Input::Generated("answer")),
            Ok(Action::Finish)
        ));
        assert!(Dux.next(Input::Generated(" ")).is_err());
    }
}
