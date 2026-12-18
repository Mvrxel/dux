use super::state::{Command, State};
use dux_protocol::{Decision, Prompt, Start, Steer};
use opentui::prelude::{App, Input, Text, Theme, Widget};
use std::{cell::RefCell, rc::Rc, sync::mpsc};
use uuid::Uuid;

/// Whether a reply answers a pending approval, and how.
pub(super) fn answer(reply: &str) -> Option<bool> {
    match reply.to_ascii_lowercase().as_str() {
        "y" | "yes" | "approve" => Some(true),
        "n" | "no" | "reject" => Some(false),
        _ => None,
    }
}

/// Where the composer, the send button and the approval buttons put what the user asks for.
pub(super) struct Outbox {
    pub(super) input: Input,
    pub(super) arrow: Text,
    pub(super) notice: Text,
    pub(super) mode: Text,
    pub(super) state: Rc<RefCell<State>>,
    pub(super) commands: mpsc::SyncSender<Command>,
    pub(super) workflow: String,
}

pub(super) fn style_arrow(theme: Theme, arrow: &Text, value: &str) {
    if value.trim().is_empty() {
        arrow.fg(theme.muted).bg(theme.highlight_bg);
    } else {
        arrow.fg(theme.background).bg(theme.foreground);
    }
}

impl Outbox {
    pub(super) fn select_model(&self, name: &str) {
        let model = (name != "off").then(|| name.to_owned());
        let mut state = self.state.borrow_mut();
        if state.personal {
            let Some(ref slug) = model else {
                self.notice
                    .set_text("Open a project to use local tasks.")
                    .visible(true);
                return;
            };
            if !self.post(Command::SelectModel(slug.clone())) {
                return;
            }
        }
        if model.is_none() {
            state.skill = None;
        }
        state.model = model;
        self.show_mode(&state);
    }

    pub(super) fn show_mode(&self, state: &State) {
        if state.personal {
            self.mode.visible(false);
            return;
        }
        if let Some(model) = &state.model {
            let skill = state
                .skill
                .as_ref()
                .map_or_else(String::new, |s| format!(" · {s}"));
            self.mode.visible(true).set_text(format!(
                "ChatGPT · {model}{skill}   /model off for local tasks"
            ));
        } else {
            self.mode.visible(false);
        }
    }

    pub(super) fn set_input(&self, app: &App, value: &str) {
        self.input.set_value(value);
        style_arrow(app.theme(), &self.arrow, value);
    }

    pub(super) fn post(&self, command: Command) -> bool {
        let sent = self.commands.try_send(command).is_ok();
        if sent {
            self.notice.visible(false);
        } else {
            self.notice
                .set_text("Not sent. dux is still sending your earlier messages.")
                .visible(true);
        }
        sent
    }

    pub(super) fn view(&self, command: Command) -> bool {
        let mut state = self.state.borrow_mut();
        if state.navigating || !self.input.value().is_empty() {
            self.notice
                .set_text("Finish your message before switching.")
                .visible(true);
            return false;
        }
        state.navigating = self.post(command);
        state.navigating
    }

    pub(super) fn browse(&self, direction: i8) {
        let (space, id) = {
            let state = self.state.borrow();
            let Some(page) = state.snapshot.as_ref() else {
                return;
            };
            let focus = match direction {
                -1 => page
                    .entries
                    .iter()
                    .rev()
                    .nth(1)
                    .map(|e| e.run.id)
                    .or(page.previous),
                1 => page.next,
                _ => None,
            };
            if direction != 0 && focus.is_none() {
                return;
            }
            (page.space.id, focus)
        };
        self.view(Command::Focus { space, id });
    }

    pub(super) fn send(&self, app: &App) {
        let value = self.input.value();
        let text = value.trim();
        if text.is_empty() {
            return;
        }
        let state = self.state.borrow();
        if state.submitting {
            return;
        }
        if state.navigating {
            self.notice
                .set_text("Opening space… Send again when ready.")
                .visible(true);
            return;
        }
        let space = state.space;
        let request_id = state
            .retry
            .as_ref()
            .filter(|r| {
                r.space == space
                    && r.target == state.reply
                    && r.quote == state.quote
                    && r.text == text
            })
            .map_or_else(Uuid::new_v4, |r| r.request);
        let command = match (state.reply, state.pending(), answer(text), &state.model) {
            (Some(id), _, _, _) => Command::Steer {
                space,
                id,
                input: Steer {
                    request_id,
                    text: text.into(),
                },
            },
            (None, Some((id, approval)), Some(allow), _)
                if !state.personal && state.quote.is_none() =>
            {
                Command::Decide {
                    id,
                    decision: Decision { approval, allow },
                }
            }
            (_, _, _, Some(model)) => Command::Prompt(
                space,
                Prompt {
                    reply_to: state.quote,
                    attention: state.attention.clone(),
                    delivery: None,
                    request_id,
                    model: model.clone(),
                    skills: state.skill.iter().cloned().collect(),
                    text: text.to_owned(),
                },
            ),
            _ => Command::Start(
                space,
                Start {
                    request_id,
                    task: text.into(),
                    workflow: self.workflow.clone(),
                },
            ),
        };
        let uses_skill = matches!(command, Command::Prompt(..));
        let latest = matches!(command, Command::Start(..) | Command::Prompt(..))
            && state.snapshot.as_ref().is_some_and(|p| p.focus.is_some());
        let personal = state.personal && uses_skill;
        drop(state);
        if self.post(command) {
            if personal {
                self.state.borrow_mut().submitting = true;
                return;
            }
            self.set_input(app, "");
            let mut state = self.state.borrow_mut();
            state.retry = None;
            if uses_skill {
                state.skill = None;
                self.show_mode(&state);
            }
            state.reply = None;
            state.attention = None;
            state.quote = None;
            drop(state);
            if latest {
                self.browse(0);
            }
        }
    }

    /// Answers the approval on screen, if one is still waiting.
    pub(super) fn decide(&self, allow: bool) {
        if self.state.borrow().navigating {
            return;
        }
        let pending = self.state.borrow().pending();
        if let Some((id, approval)) = pending {
            self.post(Command::Decide {
                id,
                decision: Decision { approval, allow },
            });
        }
    }
}
