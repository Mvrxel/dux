use crate::Error;
use dux_protocol::Message;

const SYSTEM: &str = include_str!("prompt/system.md");

pub struct Skill {
    pub name: String,
    pub instructions: String,
}

pub struct Context<'a> {
    /// The conversation a request belongs to. Its requests share what the model has already read.
    pub space: i64,
    pub project: Option<&'a str>,
    pub skills: &'a [Skill],
    pub history: &'a [Vec<Message>],
    pub current: &'a [Message],
    /// What the space adds to the current message. The host sends it after the messages.
    pub board: Option<&'a str>,
    /// Limit for everything but the history, which has its own.
    pub budget_bytes: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tools {
    Work,
    /// Reads a space and hands work over, without effects of its own.
    Respond,
    None,
}

impl Tools {
    pub fn code(self) -> Option<(&'static str, &'static str)> {
        match self {
            Self::Work => Some(("Do the work in this space.", crate::CODE)),
            Self::Respond => Some(("Read this space and hand work over.", crate::READ)),
            Self::None => None,
        }
    }
}

/// A request in the order the model reads it. A provider reuses what it has already read up to
/// the first difference, so what changes from message to message comes last.
pub struct ModelRequest {
    pub space: i64,
    /// Reasoning effort, for models that take one.
    pub effort: &'static str,
    pub tools: Tools,
    /// Rules that hold for every message.
    pub instructions: String,
    pub messages: Vec<Message>,
    /// Rules for the current message only.
    pub guidance: String,
    pub continuation: Vec<serde_json::Value>,
}

pub(super) fn build(ctx: Context<'_>, tools: Tools) -> Result<ModelRequest, Error> {
    let system = if tools == Tools::Respond {
        crate::RESPONDER
    } else {
        SYSTEM
    };
    let mut instructions = system.trim_end().to_owned();
    if let Some(project) = ctx.project {
        instructions.push_str("\n\n# AGENTS.md\n\n");
        instructions.push_str(project);
    }
    let guidance = ctx
        .skills
        .iter()
        .map(|skill| format!("# Skill {}\n\n{}", skill.name, skill.instructions))
        .collect::<Vec<_>>()
        .join("\n\n");
    let used = ctx
        .current
        .iter()
        .map(|message| message.text.len())
        .chain([
            instructions.len(),
            guidance.len(),
            ctx.board.map_or(0, str::len),
        ])
        .fold(0usize, usize::saturating_add);
    if used > ctx.budget_bytes {
        return Err(Error(
            "Project instructions and current task exceed the context budget.",
        ));
    }
    Ok(ModelRequest {
        space: ctx.space,
        effort: "medium",
        tools,
        instructions,
        messages: ctx
            .history
            .iter()
            .flatten()
            .chain(ctx.current)
            .cloned()
            .collect(),
        guidance,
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
    fn a_skill_follows_the_messages_and_the_budget_leaves_the_history_out() {
        let history = [
            vec![message("old"), message("answer")],
            vec![message("new")],
        ];
        let current = [message("now")];
        let skills = [Skill {
            name: "verify".into(),
            instructions: "Check it".into(),
        }];
        let context = |skills, board, budget_bytes| Context {
            space: 1,
            project: None,
            skills,
            history: &history,
            current: &current,
            board,
            budget_bytes,
        };
        let base = SYSTEM.trim_end().len();
        let plain = build(context(&[], None, base + 3), Tools::Work).expect("enough space");
        let texts = plain.messages.iter().map(|m| m.text.as_str());
        assert_eq!(texts.collect::<Vec<_>>(), ["old", "answer", "new", "now"]);
        assert_eq!(plain.guidance, "");
        let skilled = build(context(&skills, None, base + 64), Tools::Work).expect("enough space");
        assert_eq!(skilled.instructions, plain.instructions);
        assert_eq!(skilled.messages, plain.messages);
        assert_eq!(skilled.guidance, "# Skill verify\n\nCheck it");
        assert!(Dux.next(Input::Work(context(&[], None, base + 2))).is_err());
        assert!(
            Dux.next(Input::Work(context(&[], Some("{}"), base + 4)))
                .is_err()
        );
        assert!(matches!(
            Dux.next(Input::Generated("answer")),
            Ok(Action::Finish)
        ));
        assert!(Dux.next(Input::Generated(" ")).is_err());
    }
}
