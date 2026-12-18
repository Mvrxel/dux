//! Where the user writes: the mode, notice and reply target lines above the input and its send button.

use super::{
    bubble::{Shape, shape},
    outbox::{Outbox, style_arrow},
    state::{Command, State},
    theme::Styles,
};
use opentui::prelude::{
    Align, App, Container, Custom, Input, MousePointer, Rect, Text, View, Widget,
};
use std::{cell::RefCell, rc::Rc, sync::mpsc};

pub(super) struct Composer {
    pub(super) view: Custom<Shape>,
    /// The model and skill the next message goes to.
    pub(super) mode: Text,
    pub(super) notice: Text,
    /// The run being steered or the message being quoted.
    pub(super) target: Text,
    pub(super) input: Input,
    pub(super) arrow: Text,
    pub(super) prompt: Text,
    pub(super) send: View,
}

impl Composer {
    pub(super) fn new(app: &App, styles: &Styles, state: &Rc<RefCell<State>>) -> Self {
        let target = Text::new(app, "").margin_x(2).visible(false);
        styles.bind(&target, |text, t| {
            text.fg(t.accent);
        });
        let notice = Text::new(app, "").margin_x(2).visible(false);
        styles.bind(&notice, |text, t| {
            text.fg(t.error);
        });
        let input = styles
            .input(app)
            .max_length(if state.borrow().personal { 16384 } else { 512 })
            .grow(1.0)
            .min_width(0);
        let arrow = Text::new(app, " ↑ ").bold().selectable(false);
        styles.bind(&arrow, {
            let input = input.clone();
            move |arrow, t| style_arrow(t, arrow, &input.value())
        });
        input.on_change({
            let arrow = arrow.clone();
            let state = Rc::clone(state);
            move |cx, value| {
                style_arrow(cx.theme(), &arrow, value);
                if let Ok(mut state) = state.try_borrow_mut() {
                    state.begin_draft(value.is_empty());
                }
            }
        });
        let mode = styles.muted(app, "").margin_x(2).visible(false);
        let send = View::new(app)
            .shrink(0.0)
            .mouse_pointer(MousePointer::POINTER)
            .child(&arrow);
        let prompt = Text::new(app, "›").bold().shrink(0.0);
        let view = shape(app, styles, |t| t.surface)
            .row()
            .align_items(Align::Center)
            .gap(1)
            .shrink(0.0)
            .child(&prompt)
            .child(&input)
            .child(&send);
        input.on_resize({
            let input = input.clone();
            let state = Rc::clone(state);
            move |_, rect| {
                input.placeholder(placeholder(rect.width, &state.borrow()));
            }
        });
        Self {
            view,
            mode,
            notice,
            target,
            input,
            arrow,
            prompt,
            send,
        }
    }

    /// Sends what this composer holds to the server.
    pub(super) fn outbox(
        &self,
        state: Rc<RefCell<State>>,
        commands: mpsc::SyncSender<Command>,
        workflow: String,
    ) -> Outbox {
        Outbox {
            mode: self.mode.clone(),
            arrow: self.arrow.clone(),
            input: self.input.clone(),
            notice: self.notice.clone(),
            state,
            commands,
            workflow,
        }
    }

    /// Drops the padding in a short chat.
    pub(super) fn layout(&self, chat: &View) {
        let view = self.view.clone();
        chat.on_resize(move |_, rect: &Rect| {
            view.padding_y(u16::from(rect.height >= 13.0));
        });
    }

    pub(super) fn render(&self, state: &State) {
        self.target
            .visible(state.reply.is_some() || state.quote.is_some());
        if let Some(id) = state.quote {
            let text = state
                .snapshot
                .as_deref()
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
        self.input
            .placeholder(placeholder(self.input.rect().width, state));
    }
}

pub(super) fn placeholder(width: f32, state: &State) -> &'static str {
    if state.personal {
        return "Message dux";
    }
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
