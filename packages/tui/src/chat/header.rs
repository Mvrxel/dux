//! The top of the chat: brand, space name, run title and the settings link, with the connection
//! notice below them.

use super::{outbox::Outbox, state::State, theme::Styles};
use opentui::prelude::{
    Align, App, Container, Length, MousePointer, Rect, Stylize, Text, View, Widget, WrapMode,
};
use std::rc::Rc;

pub(super) struct Header {
    pub(super) view: View,
    pub(super) brand: Text,
    pub(super) settings: Text,
    /// Shown while the server is unreachable.
    pub(super) connection: Text,
    /// The space name. A click returns to its latest run.
    context: Text,
    title: Text,
}

impl Header {
    pub(super) fn new(app: &App, styles: &Styles, outbox: &Rc<Outbox>) -> Self {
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
        let view = View::new(app)
            .row()
            .align_items(Align::Center)
            .gap(1)
            .shrink(0.0)
            .child(&brand)
            .child(&styles.text(app, "dux".bold()).shrink(0.0))
            .child(&context)
            .child(&title)
            .child(&settings);
        let connection = Text::new(app, "Connecting…")
            .align_self(Align::Center)
            .shrink(0.0);
        styles.bind(&connection, |text, t| {
            text.fg(t.warning);
        });
        context.mouse_pointer(MousePointer::POINTER).on_click({
            let outbox = Rc::clone(outbox);
            move |_, _| {
                outbox.browse(0);
                outbox.input.focus();
            }
        });
        Self {
            view,
            brand,
            settings,
            connection,
            context,
            title,
        }
    }

    /// Drops the brand pattern in a narrow chat and the padding in a short one.
    pub(super) fn layout(&self, chat: &View) {
        let (brand, view) = (self.brand.clone(), self.view.clone());
        chat.on_resize(move |_, rect: &Rect| {
            brand.visible(rect.width >= 34.0);
            view.padding_y(u16::from(rect.height >= 16.0));
        });
    }

    pub(super) fn render(&self, state: &State) {
        let page = state.snapshot.as_deref();
        let name = page.map_or("default", |p| p.space.name.as_str());
        let pinned = page.is_some_and(|p| p.focus.is_some());
        self.context.set_text(if pinned {
            format!("{name} · Ctrl+L latest")
        } else {
            name.to_string()
        });
        let Some(run) = state.current().map(|entry| &entry.run) else {
            self.title.set_text("");
            return;
        };
        self.title.set_text(format!(
            "#{}  {}  ·  {}",
            run.id,
            run.workflow,
            run.status.label()
        ));
    }
}
