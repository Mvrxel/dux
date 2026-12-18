//! The conversation: earlier tasks, the task on screen with its updates, the answer or handoff,
//! the decision, and the dots while dux works.

use super::{
    activity::{self, Transcript},
    bubble::{Dots, shape},
    handoff::Handoff,
    outbox::Outbox,
    state::State,
    theme::Styles,
};
use dux_protocol::Status;
use opentui::prelude::{
    Align, AnimationTick, App, Container, Custom, Easing, Edge, Justify, MousePointer, ScrollBox,
    Stylize, Text, Theme, Timeline, Tween, View, Widget,
};
use std::{rc::Rc, time::Duration};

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

/// A message from the user, on the right.
fn bubble(app: &App, styles: &Styles, text: &Text) -> View {
    View::new(app)
        .row()
        .justify(Justify::End)
        .padding_edge(Edge::Left, 8)
        .child(
            &shape(app, styles, |t| t.highlight_bg)
                .padding_y(1)
                .shrink(1.0)
                .min_width(0)
                .child(text),
        )
}

pub(super) struct Conversation {
    pub(super) view: ScrollBox,
    pub(super) earlier: Transcript,
    /// Opens or closes the activity panel when clicked.
    pub(super) updates_toggle: Text,
    pub(super) handoff: Handoff,
    task_row: View,
    task: Text,
    answer: Text,
    decision: Text,
    decision_row: Part,
    result: Part,
    result_text: Text,
    typing: Part,
    /// Ends the typing animation when dropped.
    _pulse: AnimationTick,
}

impl Conversation {
    pub(super) fn new(app: &App, styles: &Styles, theme: Theme, outbox: &Rc<Outbox>) -> Self {
        let task = styles.text(app, "");
        let answer = styles.text(app, "").visible(false);
        let task_row = bubble(app, styles, &task);
        let updates_toggle = styles.muted(app, "").mouse_pointer(MousePointer::POINTER);
        let handoff = Handoff::new(app, styles, outbox);
        let decision = styles.text(app, "");
        let decision_row = bubble(app, styles, &decision);
        let result_text = styles.text(app, "");
        let result = View::new(app).child(&result_text);
        let dots = Custom::new(app, Dots::new(theme.highlight_bg, theme.foreground))
            .width(Dots::WIDTH)
            .height(1)
            .shrink(0.0);
        styles.bind(&dots, |dots, t| dots.update(|dots| dots.recolor(t)));
        let pulse = dots.on_animation_tick(20.0, {
            let dots = dots.clone();
            move |_, tick| dots.update(|dots| dots.advance(tick.elapsed))
        });
        let typing = View::new(app)
            .row()
            .gap(2)
            .child(&dots)
            .child(&styles.muted(app, "dux is typing"));
        let earlier = Transcript::new(app, outbox, styles);
        let view = ScrollBox::new(app)
            .visible(false)
            .grow(1.0)
            .min_height(0)
            .sticky(true)
            .scrollbars(false)
            .child(
                &View::new(app)
                    .gap(1)
                    .padding_edge(Edge::Top, 1)
                    .child(&earlier.view)
                    .child(&task_row)
                    .child(&updates_toggle.align_self(Align::Start))
                    .child(&answer)
                    .child(handoff.view())
                    .child(&decision_row)
                    .child(&result)
                    .child(&typing),
            );
        Self {
            view,
            earlier,
            updates_toggle,
            handoff,
            task_row,
            task,
            answer,
            decision,
            decision_row: Part::new(app, decision_row),
            result: Part::new(app, result),
            result_text,
            typing: Part::new(app, typing),
            _pulse: pulse,
        }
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
            let mut answer = if state.timeline() {
                if entry.run.status == Status::Generating {
                    chat.answer().to_owned()
                } else {
                    String::new()
                }
            } else {
                state.answer(chat)
            };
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

    pub(super) fn render(&self, state: &State) {
        let entry = state.current();
        self.view.visible(entry.is_some());
        let Some(entry) = entry else {
            return;
        };
        let run = &entry.run;
        let pending = state.pending().is_some();
        let decided = match run.status {
            Status::Approved => Some(true),
            Status::Rejected => Some(false),
            _ => None,
        };
        let follow_ups = activity::follow_ups(entry);
        self.task_row.visible(!state.timeline());
        self.task
            .set_text(format!("{}{follow_ups}", state.instruction(run)));

        let count = entry.activity.len().max(run.history.len());
        self.updates_toggle.set_text(format!(
            "{}  {count} {}    Ctrl+T",
            if state.updates_open { "▾" } else { "▸" },
            if count == 1 { "update" } else { "updates" },
        ));

        self.handoff
            .render(run, pending, decided.is_some(), state.draft_open);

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
