use super::{State, activity, bubble};
use dux_protocol::Status;
use opentui::prelude::{
    Align, AnimationTick, App, Custom, Easing, Input, Markdown, ScrollBox, Stylize, Text, Theme,
    Timeline, Tween, View, Widget,
};
use std::time::Duration;

/// A message in the conversation. It brightens as it appears, and is readable from its first frame.
pub(super) struct Part {
    pub(super) view: View,
    pub(super) fade: Timeline,
}

impl Part {
    pub(super) fn new(app: &App, view: View) -> Self {
        let target = view.clone();
        let tween = Tween::new(0.3_f32, 1.0)
            .duration(Duration::from_millis(220))
            .ease(Easing::OutQuad)
            .on_update(move |_, opacity| {
                target.opacity(opacity);
            });
        let fade = Timeline::new(app)
            .autoplay(false)
            .add(Duration::ZERO, tween);
        Self { view, fade }
    }

    pub(super) fn show(&self, visible: bool) {
        if visible && !self.view.is_visible() {
            self.fade.restart();
        }
        self.view.visible(visible);
    }
}

pub(super) struct Chat {
    pub(super) title: Text,
    pub(super) welcome: View,
    pub(super) example: View,
    pub(super) body: ScrollBox,
    pub(super) task: Text,
    pub(super) answer: Text,
    pub(super) updates_toggle: Text,
    pub(super) activity: activity::Activity,
    pub(super) earlier: activity::Transcript,
    pub(super) context: Text,
    pub(super) target: Text,
    pub(super) handoff: Part,
    pub(super) handoff_text: Text,
    pub(super) card: Custom<bubble::Shape>,
    pub(super) card_title: Text,
    pub(super) card_body: Markdown,
    pub(super) operation: Text,
    pub(super) choices: View,
    pub(super) decision: Text,
    pub(super) decision_row: Part,
    pub(super) result: Part,
    pub(super) result_text: Text,
    pub(super) typing: Part,
    /// Ends the typing animation when dropped.
    pub(super) _pulse: AnimationTick,
    pub(super) input: Input,
}

impl Chat {
    pub(super) fn render_history(&self, state: &State, theme: Theme) {
        self.activity.render(state, theme);
        self.earlier.render(state, theme);
    }

    pub(super) fn render_stream(&self, state: &State, theme: Theme, earlier: bool) {
        if earlier {
            self.earlier.render(state, theme);
        }
        self.render_answer(state);
    }

    fn render_answer(&self, state: &State) {
        let Some(entry) = state.current() else { return };
        let answer = entry.run.chat.as_ref().map_or_else(String::new, |chat| {
            let mut answer = state.answer(chat);
            if let Some(reason) = &chat.error {
                if !answer.is_empty() {
                    answer.push_str("\n\n");
                }
                answer.push_str(reason);
            }
            answer
        });
        self.answer.visible(!answer.is_empty()).set_text(answer);
    }

    pub(super) fn render(&self, state: &State, theme: Theme) {
        let page = state.snapshot.as_deref();
        let name = page.map_or("default", |p| p.space.name.as_str());
        let pinned = page.is_some_and(|p| p.focus.is_some());
        self.context.set_text(if pinned {
            format!("{name} · Ctrl+L latest")
        } else {
            name.to_string()
        });
        self.target
            .visible(state.reply.is_some() || state.quote.is_some());
        if let Some(id) = state.quote {
            let text = page
                .and_then(|p| p.messages.iter().find(|m| m.message.id == id))
                .map_or_else(
                    || "Earlier message".into(),
                    |m| m.message.text.chars().take(48).collect::<String>(),
                );
            self.target.set_text(format!("↳ {text}  ·  Esc to cancel"));
        }
        if let Some(id) = state.reply {
            self.target
                .set_text(format!("↳ Steering #{}  ·  Esc to cancel", id));
        }
        self.render_history(state, theme);
        let entry = state.current();
        let run = entry.map(|entry| &entry.run);
        self.welcome.visible(page.is_some() && run.is_none());
        self.example.visible(page.is_some() && run.is_none());
        self.body.visible(run.is_some());
        let pending = state.pending().is_some();
        self.input
            .placeholder(placeholder(self.input.rect().width, state));
        let Some(run) = run else {
            self.title.set_text("");
            return;
        };
        let decided = match run.status {
            Status::Approved => Some(true),
            Status::Rejected => Some(false),
            _ => None,
        };
        self.title.set_text(format!(
            "#{}  {}  ·  {}",
            run.id,
            run.workflow,
            run.status.label()
        ));
        let follow_ups = entry.map_or_else(String::new, activity::follow_ups);
        self.task.set_text(format!("{}{follow_ups}", run.task));

        let count = entry.map_or(run.history.len(), |e| {
            e.activity.len().max(run.history.len())
        });
        self.updates_toggle.set_text(format!(
            "{}  {count} {}    Ctrl+T",
            if state.updates_open { "▾" } else { "▸" },
            if count == 1 { "update" } else { "updates" },
        ));

        self.handoff.show(!run.draft.is_empty());
        let effect = pending && run.chat.is_some();
        let expanded = state.draft_open;
        self.handoff_text.set_text(if effect {
            "Inspect the requested operation before approving."
        } else if pending {
            "The handoff is ready. Approve it?"
        } else if decided.is_some() {
            "The handoff is ready."
        } else {
            "Here is the draft so far."
        });
        self.card_title.set_text(vec![
            if state.draft_open { "▾  " } else { "▸  " }.into(),
            if effect { "Operation" } else { "handoff.md" }.bold(),
            format!("  {} lines    Ctrl+O", run.draft.lines().count()).into(),
        ]);
        self.card.align_self(if state.draft_open {
            Align::Stretch
        } else {
            Align::Start
        });

        self.operation.visible(expanded && effect);
        self.card_body.visible(expanded && !effect);
        if effect {
            self.operation.set_text(run.draft.as_str());
        } else if self
            .card_body
            .with_markdown(|shown| shown != run.draft.as_str())
        {
            self.card_body.set_markdown(run.draft.as_str());
        }
        self.choices.visible(pending);

        self.decision_row.show(decided.is_some());
        self.result.show(decided.is_some());
        match decided {
            Some(true) => {
                self.decision.set_text("Approve");
                self.result_text.set_text(vec![
                    "Approved.".bold(),
                    " The handoff is released for export.".into(),
                ]);
            }
            Some(false) => {
                self.decision.set_text("Reject");
                self.result_text.set_text(vec![
                    "Rejected.".bold(),
                    " The handoff will not be exported.".into(),
                ]);
            }
            None => (),
        }
        self.render_answer(state);
        self.typing.show(if run.chat.is_some() {
            run.status == Status::Generating
        } else {
            !pending && decided.is_none()
        });
    }
}

pub(super) fn placeholder(width: f32, state: &State) -> &'static str {
    if state.reply.is_some() {
        return if state
            .current()
            .is_some_and(|entry| entry.run.chat.is_some())
        {
            "Update this task"
        } else {
            "Add a step to this task"
        };
    }
    match (state.pending().is_some(), width < 38.0) {
        (true, true) => "y approve n reject",
        (true, false) => "Reply y to approve or n to reject",
        (false, true) => "Task · / commands",
        (false, false) => "Describe a task or type / for commands",
    }
}
