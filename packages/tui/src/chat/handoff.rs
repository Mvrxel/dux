//! The draft or requested operation, with the approval buttons below it.

use super::{
    bubble::{self, shape},
    conversation::Part,
    outbox::Outbox,
    theme::Styles,
};
use dux_protocol::Run;
use opentui::{
    prelude::{
        Align, App, Container, Custom, Edge, Markdown, MousePointer, Stylize, Text, Theme, View,
        Widget, WrapMode,
    },
    widget::MarkdownColors,
};
use std::rc::Rc;

pub(super) struct Handoff {
    part: Part,
    text: Text,
    /// Opens or closes the draft when clicked.
    pub(super) card: Custom<bubble::Shape>,
    card_title: Text,
    card_body: Markdown,
    operation: Text,
    choices: View,
}

impl Handoff {
    pub(super) fn new(app: &App, styles: &Styles, outbox: &Rc<Outbox>) -> Self {
        let text = styles.text(app, "");
        let card_title = styles.text(app, "").wrap(WrapMode::None).truncate(true);
        let card_body = Markdown::new(app)
            .task_markers("☐", "☑")
            .margin_edge(Edge::Top, 1);
        styles.bind(&card_body, |body, t| {
            body.colors(MarkdownColors {
                text: t.foreground,
                heading: t.foreground,
                code: t.accent,
                code_bg: t.surface,
                marker: t.muted,
                ..MarkdownColors::from_theme(&t)
            });
        });
        let operation = styles.text(app, "").wrap(WrapMode::Char);
        let card = shape(app, styles, |t| t.surface)
            .padding_y(1)
            .margin_edge(Edge::Top, 1)
            .align_self(Align::Start)
            .mouse_pointer(MousePointer::POINTER)
            .child(&card_title)
            .child(&card_body)
            .child(&operation);
        let decide = |allow| {
            let outbox = Rc::clone(outbox);
            move || outbox.decide(allow)
        };
        let personal = outbox.state.borrow().personal;
        let choices = View::new(app)
            .row()
            .gap(1)
            .margin_edge(Edge::Top, 1)
            .child(&button(app, styles, true, personal, decide(true)))
            .child(&button(app, styles, false, personal, decide(false)));
        let view = View::new(app).child(&text).child(&card).child(&choices);
        Self {
            part: Part::new(app, view),
            text,
            card,
            card_title,
            card_body,
            operation,
            choices,
        }
    }

    pub(super) fn view(&self) -> &View {
        &self.part.view
    }

    /// Shows the run's draft, folded unless `expanded`, and the buttons while it awaits approval.
    pub(super) fn render(&self, run: &Run, pending: bool, decided: bool, expanded: bool) {
        self.part.show(!run.draft.is_empty());
        let effect = pending && run.chat.is_some();
        self.text.set_text(if effect {
            "Inspect the requested operation before approving."
        } else if pending {
            "The handoff is ready. Approve it?"
        } else if decided {
            "The handoff is ready."
        } else {
            "Here is the draft so far."
        });
        self.card_title.set_text(vec![
            if expanded { "▾  " } else { "▸  " }.into(),
            if effect { "Operation" } else { "handoff.md" }.bold(),
            format!("  {} lines    Ctrl+O", run.draft.lines().count()).into(),
        ]);
        self.card.align_self(if expanded {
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
    }
}

fn button(
    app: &App,
    styles: &Styles,
    approve: bool,
    personal: bool,
    press: impl Fn() + 'static,
) -> Custom<bubble::Shape> {
    let fill = move |t: Theme| {
        if approve {
            t.foreground
        } else {
            t.highlight_bg
        }
    };
    let label = Text::new(app, "");
    styles.bind(&label, move |label, t| {
        label.set_text(if personal && approve {
            vec![
                "Allow once".fg(t.background).bold(),
                "  F7".fg(t.highlight_bg),
            ]
        } else if personal {
            vec!["Reject".fg(t.foreground), "  F8".fg(t.muted)]
        } else if approve {
            vec!["Approve".fg(t.background).bold(), "  y".fg(t.highlight_bg)]
        } else {
            vec!["Reject".fg(t.foreground), "  n".fg(t.muted)]
        });
    });
    let button = Custom::new(app, bubble::Shape(fill(app.theme())))
        .padding_x(2)
        .shrink(0.0)
        .mouse_pointer(MousePointer::POINTER)
        .child(&label)
        .on_click(move |_, _| press());
    styles.bind(&button, move |button, t| button.update(|b| b.0 = fill(t)));
    let target = button.clone();
    button.on_hover(move |cx, over| {
        use opentui::animation::Interpolate;
        let t = cx.theme();
        let base = fill(t);
        target.update(|b| {
            b.0 = if over {
                base.interpolate(&t.accent, 0.3)
            } else {
                base
            }
        });
    })
}
