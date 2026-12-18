//! The chat screen's parts, rendered together from the shared state.

mod activity;
mod bubble;
mod composer;
mod conversation;
mod handoff;
mod header;
mod keys;
mod updates;
mod welcome;

use crate::{art, commands, dev_tools, outbox, settings, state, theme};
use activity::Activity;
use composer::Composer;
use conversation::Conversation;
use header::Header;
use opentui::prelude::{Align, App, Container, Justify, Length, Theme, View, Widget};
use outbox::Outbox;
use state::{Command, State};
use std::{cell::RefCell, rc::Rc, sync::mpsc};
use theme::{Profile, Styles};
#[cfg(test)]
pub(crate) use welcome::EXAMPLE;
use welcome::Welcome;

struct Chat {
    header: Header,
    welcome: Welcome,
    conversation: Conversation,
    composer: Composer,
    activity: Activity,
}

impl Chat {
    /// Renders the parts that color their text spans from the theme.
    fn render_history(&self, state: &State, theme: Theme) {
        self.activity.render(state, theme);
        self.conversation.earlier.render(state, theme);
    }

    fn render(&self, state: &State, theme: Theme) {
        self.header.render(state);
        self.composer.render(state);
        self.render_history(state, theme);
        self.welcome.render(state);
        self.conversation.render(state);
    }

    /// Opens or closes a panel, such as the activity or the draft, and shows the change.
    fn toggle(&self, app: &App, state: &RefCell<State>, open: fn(&mut State) -> &mut bool) {
        let mut state = state.borrow_mut();
        let open = open(&mut state);
        *open = !*open;
        self.render(&state, app.theme());
    }
}

pub(super) fn mount_with_profile(
    app: &App,
    commands: mpsc::SyncSender<Command>,
    workflow: String,
    space: i64,
    profile: Profile,
    model: Option<String>,
) -> mpsc::Receiver<commands::Command> {
    let colors = profile.colors(app, profile.current());
    app.set_theme(colors.ui);
    let styles = Rc::new(Styles::default());
    let state = Rc::new(RefCell::new(State {
        space,
        personal: model.is_some(),
        model,
        ..State::default()
    }));
    let composer = Composer::new(app, &styles, &state);
    let outbox = Rc::new(composer.outbox(Rc::clone(&state), commands, workflow));
    let header = Header::new(app, &styles, &outbox);
    let status = styles.muted(app, "").shrink(0.0).align_self(Align::Center);
    let welcome = Welcome::new(
        app,
        &styles,
        colors,
        &composer.input,
        state.borrow().personal,
    );
    let activity = Activity::new(app, &styles);
    let conversation = Conversation::new(app, &styles, colors.ui, &outbox);

    let chat = Rc::new(Chat {
        header,
        welcome,
        conversation,
        composer,
        activity,
    });
    let (screen, chat_body, column) = chat.layout(app, &status);
    let header = &chat.header;
    let composer = &chat.composer;
    let welcome = &chat.welcome;
    let open_settings = settings::mount(
        app,
        &chat_body,
        &header.settings,
        &composer.input,
        &outbox.workflow,
        settings::Appearance {
            profile,
            styles: Rc::clone(&styles),
            apply: Box::new({
                let brand = header.brand.clone();
                let prompt = composer.prompt.clone();
                let banner = welcome.banner.clone();
                move |prefs, colors| {
                    let accent = colors.ui.accent;
                    brand.fg(accent);
                    prompt.fg(accent);
                    column.max_width(if prefs.full_width {
                        Length::Percent(100.0)
                    } else {
                        88.into()
                    });
                    banner.update(|art| {
                        art.palette = colors;
                        art.landscape = !prefs.minimal;
                    });
                }
            }),
        },
    );
    dev_tools::mount(app, &screen, status, &styles);
    let accounts = commands::mount(
        app,
        &screen,
        &chat_body,
        &composer.input,
        open_settings,
        &styles,
        Rc::clone(&outbox),
    );
    styles.apply(app, colors.ui);
    app.focus(&composer.input);

    bind(app, &styles, Rc::clone(&chat), &outbox);
    updates::listen(app, Rc::clone(&chat), Rc::clone(&outbox));
    keys::listen(app, chat_body, chat, outbox);
    accounts
}

impl Chat {
    fn layout(&self, app: &App, status: &opentui::prelude::Text) -> (View, View, View) {
        let Self {
            header,
            composer,
            welcome,
            activity,
            conversation,
        } = self;
        let column = View::new(app)
            .width(Length::Percent(100.0))
            .align_self(Align::Center)
            .justify(Justify::Center)
            .grow(1.0)
            .min_height(0)
            .child(&welcome.view)
            .child(&conversation.view)
            .child(&composer.mode)
            .child(&composer.notice)
            .child(&composer.target)
            .child(&composer.view)
            .child(&welcome.example);
        let chat_frame = View::new(app)
            .grow(1.0)
            .min_width(0)
            .min_height(0)
            .child(&column);
        let area = View::new(app)
            .grow(1.0)
            .min_height(0)
            .gap(1)
            .child(&chat_frame)
            .child(&activity.view);
        activity.layout(&area);
        let chat_body = View::new(app)
            .grow(1.0)
            .min_height(0)
            .child(&header.view)
            .child(&header.connection)
            .child(&area);
        let screen = View::new(app)
            .padding_x(2)
            .grow(1.0)
            .min_height(0)
            .min_width(0)
            .child(status)
            .child(&chat_body);
        header.layout(&chat_body);
        composer.layout(&chat_frame);
        welcome.layout(&chat_frame);

        (screen, chat_body, column)
    }
}
fn bind(app: &App, styles: &Styles, chat: Rc<Chat>, outbox: &Rc<Outbox>) {
    let state = &outbox.state;
    styles.bind(&chat, {
        let state = Rc::clone(state);
        move |chat, t| chat.render_history(&state.borrow(), t)
    });
    chat.composer.send.on_click({
        let outbox = Rc::clone(outbox);
        let chat = Rc::clone(&chat);
        move |cx, _| {
            outbox.send(cx);
            outbox.input.focus();
            chat.render(&outbox.state.borrow(), cx.theme());
        }
    });
    chat.render(&state.borrow(), app.theme());
    chat.conversation.updates_toggle.on_click({
        let (chat, state) = (Rc::clone(&chat), Rc::clone(state));
        move |cx, _| {
            chat.toggle(cx, &state, |state| &mut state.updates_open);
            chat.composer.input.focus();
        }
    });
    chat.conversation.handoff.card.on_click({
        let (chat, state) = (Rc::clone(&chat), Rc::clone(state));
        move |cx, _| {
            chat.toggle(cx, &state, |state| &mut state.draft_open);
            chat.composer.input.focus();
        }
    });
}
