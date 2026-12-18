//! The home screen of an empty space: the banner, a question, and an example task to try.

use super::{
    art::Banner,
    state::State,
    theme::{Colors, Styles},
};
use opentui::prelude::{
    Align, Alignment, App, Container, Custom, Edge, Input, Length, MousePointer, Overflow, Rect,
    View, Widget,
};

pub(crate) const EXAMPLE: &str = "Ship a fix; Reproduce the bug; Test the retry";

pub(super) struct Welcome {
    pub(super) view: View,
    pub(super) banner: Custom<Banner>,
    /// Fills a blank composer with `EXAMPLE` when clicked.
    pub(super) example: View,
}

impl Welcome {
    pub(super) fn new(
        app: &App,
        styles: &Styles,
        colors: Colors,
        input: &Input,
        personal: bool,
    ) -> Self {
        let banner = Custom::new(
            app,
            Banner {
                palette: colors,
                landscape: true,
            },
        )
        .width(Length::Percent(100.0))
        .max_width(92)
        .align_self(Align::Center);
        let view = View::new(app).visible(false).child(&banner).child(
            &styles
                .text(app, "What should we work on?")
                .bold()
                .align(Alignment::Center),
        );
        let example_text = if personal {
            "Help me plan my week"
        } else {
            EXAMPLE
        };
        let sample = styles.muted(app, example_text).selectable(false);
        let example = View::new(app)
            .row()
            .gap(2)
            .align_self(Align::Center)
            .child(&styles.text(app, "Try").selectable(false))
            .child(&sample)
            .overflow(Overflow::Hidden)
            .visible(false)
            .mouse_pointer(MousePointer::POINTER)
            .on_hover(move |cx, over| {
                sample.fg(if over {
                    cx.theme().foreground
                } else {
                    cx.theme().muted
                });
            })
            .on_click({
                let input = input.clone();
                move |_, _| {
                    if input.value().is_empty() {
                        input.insert(example_text).focus();
                    }
                }
            });
        Self {
            view,
            banner,
            example,
        }
    }

    /// Shrinks or hides the banner and the example as the chat gets smaller.
    pub(super) fn layout(&self, chat: &View) {
        let (view, banner, example) =
            (self.view.clone(), self.banner.clone(), self.example.clone());
        chat.on_resize(move |_, rect: &Rect| {
            let space = u16::from(rect.height >= 13.0);
            view.gap(space).margin_edge(Edge::Bottom, space);
            banner
                .visible(rect.height >= 13.0 && rect.width >= 37.0)
                .height(if rect.height >= 19.0 { 10 } else { 6 });
            example.height(u16::from(rect.height >= 12.0 && rect.width >= 50.0));
        });
    }

    pub(super) fn render(&self, state: &State) {
        let empty = state.snapshot.is_some() && state.current().is_none();
        self.view.visible(empty);
        self.example.visible(empty);
    }
}
