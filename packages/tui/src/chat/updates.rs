//! Applies what the session threads report: snapshots, a lost connection and messages not sent.

use super::{
    Chat,
    outbox::Outbox,
    state::{Retry, State, Update},
};
use dux_protocol::{SpaceSnapshot, Status};
use opentui::prelude::{App, Widget};
use std::{rc::Rc, sync::Arc};

pub(super) fn listen(app: &App, chat: Rc<Chat>, outbox: Rc<Outbox>) {
    app.on_message(move |cx, update: &Update| match update {
        Update::Accepted(message) => {
            let mut state = outbox.state.borrow_mut();
            state.submitting = false;
            if state.space == message.space && outbox.input.value().trim() == message.text {
                outbox.set_input(cx, "");
                state.quote = None;
                state.attention = None;
                state.retry = None;
                let latest = state.snapshot.as_ref().is_some_and(|p| p.focus.is_some());
                chat.render(&state, cx.theme());
                drop(state);
                if latest {
                    outbox.browse(0);
                }
            }
        }
        Update::Text(updates) => {
            let mut state = outbox.state.borrow_mut();
            if let Some(page) = state.snapshot.as_mut() {
                let page = Arc::make_mut(page);
                let current = page.entries.last().map(|e| e.run.id);
                let mut earlier = false;
                for update in updates {
                    earlier |= Some(update.run()) != current;
                    update.apply(page);
                }
                chat.conversation.render_stream(&state, cx.theme(), earlier);
            }
        }
        Update::Offline => {
            chat.header
                .connection
                .set_text("Reconnecting…")
                .visible(true);
        }
        Update::Failed {
            retry,
            navigation,
            error,
        } => {
            let mut state = outbox.state.borrow_mut();
            if retry.is_some() {
                state.submitting = false;
            }
            if *navigation {
                state.navigating = false;
            }
            chat.composer
                .notice
                .set_text(format!("Not sent. {error}"))
                .visible(true);
            if let Some(retry) = retry
                && state.space == retry.space
            {
                restore(cx, &outbox, &mut state, retry);
            }
            chat.render(&state, cx.theme());
        }
        Update::Snapshot(page, switched) => {
            chat.header.connection.visible(false);
            let mut state = outbox.state.borrow_mut();
            receive(&chat, &outbox, &mut state, page, *switched);
            chat.render(&state, cx.theme());
            if *switched {
                chat.conversation.view.scroll_to_bottom();
                chat.activity.latest();
            }
        }
    });
}

/// Puts a message that was not sent back into an empty composer, aimed where it was, so Enter
/// retries it under the same request.
fn restore(app: &App, outbox: &Outbox, state: &mut State, retry: &Retry) {
    if outbox.input.value().is_empty() {
        outbox.set_input(app, &retry.text);
        state.reply = retry.target;
        state.attention.clone_from(&retry.attention);
        state.quote = retry.quote;
        if state.model.is_some() && state.skill.is_none() {
            state.skill.clone_from(&retry.skill);
            outbox.show_mode(state);
        }
    }
    state.retry = Some(retry.clone());
}

/// Takes the space's new snapshot. After a switch, drops what was aimed at the previous view.
fn receive(
    chat: &Chat,
    outbox: &Outbox,
    state: &mut State,
    page: &Arc<SpaceSnapshot>,
    switched: bool,
) {
    if state.current().map(|e| e.run.id) != page.entries.last().map(|e| e.run.id) {
        state.draft_open = false;
    }
    if switched {
        if state.space != page.space.id {
            state.updates_open = false;
            state.skill = None;
            outbox.show_mode(state);
            state.retry = None;
        }
        state.navigating = false;
        state.reply = None;
        state.attention = None;
        state.quote = None;
        state.draft_open = false;
        chat.composer.notice.visible(false);
    }
    if let Some(entry) = page.entries.last()
        && entry.run.chat.is_some()
        && let Status::AwaitingApproval { approval } = entry.run.status
        && state.pending() != Some((entry.run.id, approval))
    {
        state.draft_open = true;
    }
    state.space = page.space.id;
    state.snapshot = Some(Arc::clone(page));
}
