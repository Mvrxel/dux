//! Chat shortcuts: send, browse runs, steer or quote, open the activity and the draft, and scroll.

use super::{Chat, outbox::Outbox};
use opentui::prelude::{App, KeyEvent, View, Widget};
use std::rc::Rc;

/// Handles chat keys while `screen` is visible.
pub(super) fn listen(app: &App, screen: View, chat: Rc<Chat>, outbox: Rc<Outbox>) {
    app.on_key_capture(move |cx, key| {
        if !screen.is_visible() || !handle(cx, &chat, &outbox, key) {
            return;
        }
        if key.matches("ctrl+r") || key.matches("esc") || key.matches("enter") {
            chat.render(&outbox.state.borrow(), cx.theme());
        }
        cx.stop_propagation();
    });
}

/// Acts on a key, returning whether it was a chat shortcut.
fn handle(app: &App, chat: &Chat, outbox: &Outbox, key: &KeyEvent) -> bool {
    let state = &outbox.state;
    let body = &chat.conversation.view;
    if key.matches("enter") {
        outbox.send(app);
    } else if (key.matches("f7") || key.matches("f8"))
        && state.borrow().personal
        && state.borrow().pending().is_some()
    {
        outbox.decide(key.matches("f7"));
    } else if key.matches("ctrl+p") {
        outbox.browse(-1);
    } else if key.matches("ctrl+n") {
        outbox.browse(1);
    } else if key.matches("ctrl+l") {
        outbox.browse(0);
    } else if key.matches("ctrl+r") {
        steer(outbox);
    } else if key.matches("esc")
        && (state.borrow().reply.is_some() || state.borrow().quote.is_some())
    {
        let mut state = state.borrow_mut();
        state.reply = None;
        state.quote = None;
    } else if key.matches("esc") && state.borrow().updates_open {
        chat.toggle(app, state, |state| &mut state.updates_open);
    } else if key.matches("pageup") && state.borrow().updates_open {
        chat.activity.scroll(-8.0);
    } else if key.matches("pagedown") && state.borrow().updates_open {
        chat.activity.scroll(8.0);
    } else if key.matches("ctrl+t") {
        chat.toggle(app, state, |state| &mut state.updates_open);
    } else if key.matches("ctrl+o") {
        chat.toggle(app, state, |state| &mut state.draft_open);
    } else if key.matches("up") {
        body.scroll_by(0.0, -1.0);
    } else if key.matches("down") {
        body.scroll_by(0.0, 1.0);
    } else if key.matches("pageup") {
        body.scroll_by(0.0, -10.0);
    } else if key.matches("pagedown") {
        body.scroll_by(0.0, 10.0);
    } else {
        return false;
    }
    true
}

/// Quotes the focused message of a model chat, or steers the run on screen.
fn steer(outbox: &Outbox) {
    let mut state = outbox.state.borrow_mut();
    if !state.navigating
        && let Some(entry) = state.current()
        && (entry.run.status.can_steer() || state.model.is_some())
    {
        if state.model.is_some() && entry.run.workflow == dux_protocol::workflow::CHAT {
            state.quote = state.focus_message();
        } else if entry.run.status.can_steer() {
            state.reply = Some(entry.run.id);
        }
        outbox.input.focus();
    }
}
