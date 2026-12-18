use super::{
    bubble::{self, shape},
    outbox::Outbox,
    theme::Styles,
};
use opentui::{
    prelude::{
        Align, App, Container, Custom, Edge, Length, Markdown, MousePointer, Stylize, Text, Theme,
        View, Widget, WrapMode,
    },
    widget::MarkdownColors,
};
use std::rc::Rc;

/// The top row: brand, space name, run title and the settings link.
pub(super) struct Header {
    pub(super) view: View,
    pub(super) brand: Text,
    pub(super) context: Text,
    pub(super) title: Text,
    pub(super) settings: Text,
}

pub(super) fn header(app: &App, styles: &Styles) -> Header {
    let title = styles
        .muted(app, "")
        .wrap(WrapMode::None)
        .truncate(true)
        .grow(1.0)
        .min_width(0)
        .height(1);
    let brand = Text::new(app, "░▒▓").shrink(0.0);
    let settings = Text::new(app, "")
        .shrink(0.0)
        .selectable(false)
        .mouse_pointer(MousePointer::POINTER);
    styles.bind(&settings, |text, t| {
        text.set_text(vec!["Settings".fg(t.foreground), "  F2".fg(t.muted)]);
    });
    let context = Text::new(app, "")
        .truncate(true)
        .wrap(WrapMode::None)
        .max_width(Length::Percent(35.0))
        .min_width(0);
    styles.bind(&context, |text, t| {
        text.fg(t.accent);
    });
    let header = View::new(app)
        .row()
        .align_items(Align::Center)
        .gap(1)
        .shrink(0.0)
        .child(&brand)
        .child(&styles.text(app, "dux".bold()).shrink(0.0))
        .child(&context)
        .child(&title)
        .child(&settings);
    Header {
        view: header,
        brand,
        context,
        title,
        settings,
    }
}

/// The draft or requested operation, with the approval buttons below it.
pub(super) struct Handoff {
    pub(super) view: View,
    pub(super) text: Text,
    pub(super) card: Custom<bubble::Shape>,
    pub(super) card_title: Text,
    pub(super) card_body: Markdown,
    pub(super) operation: Text,
    pub(super) choices: View,
}

pub(super) fn handoff(app: &App, styles: &Styles, outbox: &Rc<Outbox>) -> Handoff {
    let handoff_text = styles.text(app, "");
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
    let choices = View::new(app)
        .row()
        .gap(1)
        .margin_edge(Edge::Top, 1)
        .child(&button(app, styles, true, decide(true)))
        .child(&button(app, styles, false, decide(false)));
    let handoff = View::new(app)
        .child(&handoff_text)
        .child(&card)
        .child(&choices);
    Handoff {
        view: handoff,
        text: handoff_text,
        card,
        card_title,
        card_body,
        operation,
        choices,
    }
}

fn button(
    app: &App,
    styles: &Styles,
    approve: bool,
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
        label.set_text(if approve {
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
