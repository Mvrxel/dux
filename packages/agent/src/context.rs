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

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tools {
    Project,
    Personal,
    /// Reads a project and hands work over, without effects of its own.
    Respond,
    None,
}

impl Tools {
    pub fn code(self) -> Option<(&'static str, &'static str)> {
        match self {
            Self::Project => Some(("Run code in the project.", crate::CODE)),
            Self::Respond => Some(("Read the project and hand work over.", crate::RESPOND)),
            Self::Personal => Some((
                "Use available operations in the current space.",
                "Write a JavaScript function body with await and return. Use api() to list available operations. Read only the relevant messages. Return data to the model, then answer the user in normal assistant text.",
            )),
            Self::None => None,
        }
    }
}

pub struct ModelRequest {
    pub tools: Tools,
    pub instructions: String,
    pub messages: Vec<Message>,
    pub continuation: Vec<serde_json::Value>,
}

fn cost(messages: &[Message]) -> usize {
    messages
        .iter()
        .fold(0usize, |n, m| n.saturating_add(m.text.len()))
}

pub(super) fn build(ctx: Context<'_>, tools: Tools) -> Result<ModelRequest, Error> {
    let system = if tools == Tools::Personal {
        if ctx.project.is_some() || !ctx.skills.is_empty() {
            return Err(Error(
                "A personal conversation cannot load project instructions.",
            ));
        }
        crate::PERSONAL
    } else if tools == Tools::None {
        crate::ANNOUNCE
    } else {
        SYSTEM
    };
    let mut instructions = system.trim_end().to_owned();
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
    let remaining = ctx
        .budget_bytes
        .checked_sub(instructions.len())
        .and_then(|n| n.checked_sub(cost(ctx.current)))
        .ok_or(Error(
            "Project instructions and current task exceed the context budget.",
        ))?;
    let mut messages = crate::sources::select(ctx.history, remaining);
    messages.extend_from_slice(ctx.current);
    Ok(ModelRequest {
        tools,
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
        let request = build(context(base + 6), Tools::Project).expect("enough space");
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
