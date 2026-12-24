use super::*;
use crate::threads;
use dux_client::chat::apart;
use dux_protocol::{
    ActivityKind, ChatPart, Control, Decision, Entry, Message, Role, Status, workflow,
};
use rune::{GrowthSpec, Spring};
use uuid::Uuid;

/// Rows take their new height at once, so the newest words are never cut off below the view.
const ROWS: GrowthSpec = GrowthSpec {
    spring: Spring::NONE,
    edge: rune::edge::FEATHER,
};

/// One message with what stands right above and below it. A long list needs a key and the full
/// height of each row.
fn exchange(id: Uuid) -> El {
    col()
        .key(format!("exchange-{id}"))
        .w_full()
        .gap(16.0)
        .arrives_whole()
}

fn excerpt(value: &str, markdown: bool) -> String {
    let mut text = value.trim().chars().take(240).collect::<String>();
    if text.len() < value.trim().len() {
        text.push('…');
    }
    if markdown {
        let rendered = rune_kit::markdown::Rendered::new(&text);
        if let Some(block) = rendered.texts().find(|block| !block.trim().is_empty()) {
            return block.trim().to_owned();
        }
    }
    text
}

impl Palette {
    pub(super) fn messages(&self, s: &State, width: f32, reduced: bool) -> El {
        let mut list = col().w_full().max_w(792.0).px(24.0).py(12.0).gap(32.0);
        let room = (width.min(792.0) - 48.0).max(200.0);
        let id = s.page.space.id;
        if let Some(previous) = s.page.previous {
            list = list.child(
                row().key("earlier-tasks").w_full().center().child(
                    self.button("earlier", "Earlier tasks")
                        .px(12.0)
                        .child(self.note("Earlier tasks"))
                        .on_press(move |s: &mut State| s.post(Command::Browse(id, Some(previous)))),
                ),
            );
        }
        if s.personal && s.page.focus.is_none() {
            // Only messages near the view are laid out, so a long chat draws like a new one.
            let rows = list.key("rows").gap(16.0).growth(ROWS).virtualize(120.0);
            list = self.timeline(s, rows, room, reduced);
        } else {
            for entry in &s.page.entries {
                list = list.child(self.conversation(s, entry, room, reduced));
            }
        }
        col()
            .key("messages")
            .role("log")
            .label("Conversation")
            .w_full()
            .items_center()
            .grow(1.0)
            .shrink()
            .min_h(0.0)
            .scroll(ScrollSpec::stick_bottom())
            .scroll_edge_fade(10.0)
            .child(spacer())
            .child(list)
    }

    fn timeline(&self, s: &State, mut list: El, room: f32, reduced: bool) -> El {
        let width = room - 36.0;
        let thread = s.open_thread();
        let all: Vec<&ChatPart> = s.page.messages.iter().collect();
        let shown = thread.as_ref().unwrap_or(&all);
        let mut last: Option<&Message> = None;
        for part in shown {
            let message = &part.message;
            let mut row = exchange(message.id);
            // A reply shows its question only when the two are apart. A second message in
            // the same turn follows the first without repeating it.
            if let (Some(id), Some(quote)) = (message.reply_to, &part.quote)
                && apart(last, id)
            {
                let target = shown.iter().any(|p| p.message.id == id).then_some(id);
                row = row.child(self.quote(
                    message,
                    target,
                    &excerpt(&quote.text, quote.role == Role::Assistant),
                    width,
                ));
            }
            let text = &message.text;
            let highlighted = s.quote_jump.is_some_and(|(target, _)| target == message.id);
            row = row.child(self.public_message(workflow::CHAT, message, text, width, highlighted));
            if thread.is_none() && message.role == Role::User {
                let replies = threads::later(shown, message.id);
                if replies > 0 {
                    row = row.child(self.replies(message.id, replies));
                }
            }
            list = list.child(row);
            last = Some(message);
        }
        for entry in &s.page.entries {
            let run = &entry.run;
            if run.status == Status::Completed
                || thread
                    .as_ref()
                    .is_some_and(|thread| !threads::follows(&s.page, thread, entry))
            {
                continue;
            }
            if let Some(live) = self.live(entry, width, reduced)
                && let Some(answer) = run.chat.as_ref().and_then(|chat| chat.messages.last())
            {
                let mut row = exchange(answer.id);
                if let Some(id) = answer.reply_to
                    && let Some(question) = shown.iter().find(|p| p.message.id == id)
                {
                    if apart(last, id) {
                        row = row.child(self.quote(
                            answer,
                            Some(id),
                            &excerpt(
                                &question.message.text,
                                question.message.role == Role::Assistant,
                            ),
                            width,
                        ));
                    }
                    last = Some(answer);
                }
                list = list.child(row.child(live));
            }
            if let Some(reason) = run.chat.as_ref().and_then(|chat| chat.error.as_ref()) {
                list = list.child(self.warning(reason).key(format!("error-{}", run.id)));
            }
            if !run.draft.is_empty() {
                list = list.child(self.draft(entry, width).key(format!("draft-{}", run.id)));
            }
            if let Some(actions) = self.actions(s, entry) {
                list = list.child(actions);
            }
        }
        list
    }

    /// A snapshot can still include the excerpt after the original leaves the window.
    fn quote(&self, message: &Message, target: Option<Uuid>, value: &str, width: f32) -> El {
        let id = message.id;
        let mut quote = row()
            .key(format!("origin-{id}"))
            .center_y()
            .gap(7.0)
            .px(12.0)
            .py(6.0)
            .max_w(width * 0.82)
            .radius(15.0)
            .border(1.0, self.muted.alpha(0.45))
            .child(icon(&REPLY, 13.0).color(self.muted))
            .child(
                self.note(value)
                    .wrap_anywhere()
                    .max_lines(2)
                    .min_w(0.0)
                    .shrink(),
            );
        if let Some(target) = target {
            quote = quote
                .role("button")
                .label("Go to quoted message")
                .help("Go to quoted message")
                .focusable(true)
                .hover(self.track)
                .focus_ring(1.5, 2.0, self.accent)
                .on_press(move |s: &mut State, tx: &mut Tx| {
                    s.quote_jump = Some((target, id));
                    tx.scroll_center(format!("exchange-{target}"));
                });
        }
        let row = row().w_full().mb(-8.0);
        let connector = icon(&CONNECTOR, 22.0).color(self.muted.alpha(0.42));
        if message.role == Role::User {
            row.justify_end().child(quote.child(
                connector.rotate(-std::f32::consts::FRAC_PI_2).pin(
                    None,
                    None,
                    Some(-20.0),
                    Some(-8.0),
                ),
            ))
        } else {
            row.child(quote.child(connector.pin(Some(-20.0), None, None, Some(-8.0))))
        }
    }

    /// Leads from a message to the answers that came after something else was said.
    fn replies(&self, id: Uuid, count: usize) -> El {
        let words = if count == 1 {
            "1 more reply".to_owned()
        } else {
            format!("{count} more replies")
        };
        row().w_full().justify_end().mt(-26.0).child(
            self.button(&format!("thread-{id}"), "Open thread")
                .h(22.0)
                .px(8.0)
                .child(self.note(&words))
                .on_press(move |s: &mut State, tx: &mut Tx| s.show_thread(id, tx)),
        )
    }

    /// Names the open thread and leads back to the whole conversation.
    pub(super) fn thread_bar(&self) -> El {
        row().w_full().max_w(792.0).px(16.0).pb(4.0).child(
            self.button("close-thread", "Back to all messages")
                .px(8.0)
                .gap(6.0)
                .child(icon(&BACK, 13.0).color(self.muted))
                .child(self.label("All messages").color(self.muted))
                .on_press(|s: &mut State, tx: &mut Tx| {
                    s.thread = None;
                    s.quote_jump = None;
                    tx.scroll_to_bottom("messages");
                }),
        )
    }

    fn bubble(&self, value: &str, user: bool, width: f32) -> El {
        let line = row().w_full();
        let line = if user { line.justify_end() } else { line };
        line.child(self.content(value, user, width))
    }

    pub(super) fn content(&self, value: &str, user: bool, width: f32) -> El {
        self.shell(user, width).child(
            text(value)
                .font(BODY)
                .color(self.ink)
                .wrap_anywhere()
                .selectable(true),
        )
    }

    fn public_message(
        &self,
        kind: &str,
        message: &Message,
        value: &str,
        width: f32,
        highlighted: bool,
    ) -> El {
        let id = message.id;
        let markdown = message.role == Role::Assistant && kind != workflow::SCRIPT;
        let preview = value.trim().chars().take(241).collect::<String>();
        let reply = self
            .tool(&format!("quote-{id}"), "Reply to message", &REPLY)
            .help("Reply to message")
            .group_opacity(0.0, 1.0)
            .on_press(move |s: &mut State, tx: &mut Tx| {
                let text = excerpt(&preview, markdown).replace(['\n', '\r'], " ");
                s.reply = Some(Reply::Quote(id, text));
                tx.focus("composer", false);
            });
        let line = row()
            .mb(if message.role == Role::User {
                14.0
            } else {
                0.0
            })
            .key(format!("message-{id}"))
            .w_full()
            .center_y()
            .gap(4.0)
            .hover_group();
        let user = message.role == Role::User;
        let mut body = if user {
            self.content(value, true, width * 0.82)
        } else {
            self.answer(kind, message, width, false)
        };
        if highlighted {
            if !user {
                body = body.radius(12.0).padding(8.0);
            }
            body = body.border(1.5, self.accent);
        }
        if user {
            line.justify_end().child(reply).child(body)
        } else {
            line.child(body).child(reply)
        }
    }

    fn conversation(&self, s: &State, entry: &Entry, room: f32, reduced: bool) -> El {
        let run = &entry.run;
        let id = run.id;
        let width = room * if room < 490.0 { 1.0 } else { 0.75 };
        let mut body = col()
            .w_full()
            .gap(if run.chat.is_some() { 4.0 } else { 12.0 })
            .key(format!("task-{id}"));
        if let Some(chat) = &run.chat {
            let public = s.page.messages.iter().map(|p| &p.message).filter(|m| {
                // A report comes from a run of its own and answers a message of this one.
                m.run_id == id
                    || (m.role == Role::Assistant
                        && chat.messages.iter().any(|c| Some(c.id) == m.reply_to))
            });
            // Public parts the run no longer lists keep their place in the public order: an
            // opening sealed before a tool call, or a notification published after the run.
            let place = |m: &Message| s.page.messages.iter().position(|p| p.message.id == m.id);
            let mut thread: Vec<&Message> = chat.messages.iter().collect();
            for extra in public
                .clone()
                .filter(|m| !chat.messages.iter().any(|c| c.id == m.id))
            {
                let at = place(extra);
                let index = thread
                    .iter()
                    .position(|m| place(m).is_some_and(|later| Some(later) > at))
                    .unwrap_or(thread.len());
                thread.insert(index, extra);
            }
            // The answer still arriving draws once, in the live row below.
            let arriving = chat
                .messages
                .last()
                .filter(|m| {
                    m.role == Role::Assistant
                        && matches!(run.status, Status::Generating | Status::Queued)
                })
                .map(|m| m.id);
            for message in thread
                .into_iter()
                .filter(|m| !m.text.is_empty() && Some(m.id) != arriving)
            {
                if public.clone().any(|m| m.id == message.id) {
                    let value = s
                        .page
                        .tasks
                        .iter()
                        .find(|t| t.origin == message.id && run.workflow == workflow::SCRIPT)
                        .map_or(message.text.as_str(), |task| task.goal.as_str());
                    body = body.child(self.public_message(
                        &run.workflow,
                        message,
                        value,
                        width.min(room - 36.0),
                        false,
                    ));
                } else {
                    let bubble = if message.role == Role::User {
                        self.bubble(&message.text, true, width)
                    } else {
                        row()
                            .w_full()
                            .child(self.answer(&run.workflow, message, width, false))
                    };
                    body = body.child(bubble.key(format!("message-{}", message.id)));
                }
            }
            if let Some(live) = self.live(entry, width, reduced) {
                body = body.child(live);
            }
            if let Some(error) = &chat.error {
                body = body.child(
                    self.bubble(error, false, width)
                        .key(format!("failure-{id}")),
                );
            }
        } else {
            body = body.child(self.bubble(&run.task, true, width));
            for change in entry
                .activity
                .iter()
                .filter(|a| a.kind == ActivityKind::Steered)
            {
                body = body.child(
                    self.bubble(&change.text, true, width)
                        .key(format!("steer-{}", change.id)),
                );
            }
        }
        if !run.draft.is_empty() {
            if run.chat.is_none() && matches!(run.status, Status::Approved | Status::Rejected) {
                let expanded = s.expanded_handoff == Some(id);
                let description = format!("{} handoff", run.status.label());
                let summary = row().key(format!("draft-{id}")).center_y().gap(4.0).child(
                    self.button(&format!("toggle-{id}"), &description)
                        .help(&description)
                        .help_above()
                        .expanded(expanded)
                        .gap(7.0)
                        .px(10.0)
                        .fill(if run.status == Status::Approved {
                            self.green.alpha(0.10)
                        } else {
                            self.surface
                        })
                        .child(self.status(run.status))
                        .child(self.label("handoff.md"))
                        .child(icon(&CHEVRON, 14.0).color(self.muted).rotate(if expanded {
                            std::f32::consts::PI
                        } else {
                            0.0
                        }))
                        .on_press(move |s: &mut State| {
                            s.expanded_handoff = (!expanded).then_some(id);
                        }),
                );
                body = body.child(summary);
                if expanded {
                    body = body.child(self.draft(entry, width).key(format!("contents-{id}")));
                }
                return body;
            }
            let mut draft = self.draft(entry, width).key(format!("draft-{id}"));
            if let Some(actions) = self.actions(s, entry) {
                draft = draft.child(actions.pt(4.0));
            }
            return body.child(draft);
        }
        match self.actions(s, entry) {
            Some(actions) if run.status != Status::Completed => body.child(actions),
            _ => body,
        }
    }

    /// The controls under a run. A chat run that is still answering has none here: the
    /// composer carries Stop.
    fn actions(&self, s: &State, entry: &Entry) -> Option<El> {
        let run = &entry.run;
        let id = run.id;
        let space = s.page.space.id;
        let pending = matches!(run.status, Status::AwaitingApproval { .. });
        let mut items = Vec::new();
        if let Status::AwaitingApproval { approval } = run.status {
            // Rune dispatches release to the current handler for the pressed key. A
            // replacement draft must never inherit a press from the preceding one.
            for (allow, title) in [
                (true, if s.personal { "Allow once" } else { "Approve" }),
                (false, "Reject"),
            ] {
                items.push(
                    self.button(
                        &format!("{}-{id}-{approval}", title.to_lowercase().replace(' ', "-")),
                        title,
                    )
                    .px(13.0)
                    .fill(if allow {
                        self.accent
                    } else {
                        Color::TRANSPARENT
                    })
                    .hover(if allow { self.accent_hover } else { self.edge })
                    .child(self.label(title).color(if allow {
                        self.background
                    } else {
                        self.muted
                    }))
                    .on_press(move |s: &mut State| {
                        s.post(Command::Decide(id, Decision { approval, allow }))
                    })
                    .disabled(s.pending || (allow && run.draft.is_empty())),
                );
            }
        } else if !run.status.can_steer() && run.status != Status::Completed {
            items.push(self.status(run.status));
            items.push(self.note(run.status.label()));
        }
        let lead = items.len();

        if run.workflow != workflow::SCRIPT
            && run.workflow != workflow::CHAT
            && run.status.can_steer()
        {
            items.push(
                self.tool(&format!("reply-{id}"), "Reply to task", &REPLY)
                    .help("Reply to task")
                    .on_press(move |s: &mut State, tx: &mut Tx| {
                        s.reply = Some(Reply::Steer(id));
                        tx.focus("composer", false);
                    }),
            );
        }
        if let Some(chat) = &run.chat {
            let attempt = chat.attempt_id;
            if pending {
                items.push(
                    self.button(&format!("stop-{id}-{attempt}"), "Stop")
                        .px(8.0)
                        .child(self.note("Stop"))
                        .on_press(move |s: &mut State| {
                            s.post(Command::Cancel(space, id, Control::new(attempt)))
                        }),
                );
            } else if run.workflow != workflow::SCRIPT && run.status.can_resume() {
                items.push(
                    self.button(&format!("resume-{id}-{attempt}"), "Resume")
                        .px(8.0)
                        .child(self.note("Resume"))
                        .on_press(move |s: &mut State| {
                            s.post(Command::Resume(space, id, Control::new(attempt)))
                        }),
                );
            }
        }
        if items.is_empty() {
            return None;
        }
        if !run.draft.is_empty() {
            items.insert(lead, spacer());
        }
        let actions = row()
            .key(format!("actions-{id}"))
            .w_full()
            .center_y()
            .gap(4.0);
        Some(items.into_iter().fold(actions, El::child))
    }

    fn draft(&self, entry: &Entry, width: f32) -> El {
        let run = &entry.run;
        let mut card = col()
            .w(width)
            .gap(9.0)
            .pt(15.0)
            .px(16.0)
            .pb(12.0)
            .radius(12.0)
            .fill(self.surface)
            .border(1.0, self.edge);
        if run.chat.is_some() {
            return card.child(self.label("Requested operation")).child(
                text(&run.draft)
                    .font(SMALL.mono())
                    .color(self.ink)
                    .wrap_anywhere()
                    .selectable(true),
            );
        }
        for line in run.draft.lines().filter(|line| !line.is_empty()) {
            if let Some(title) = line.strip_prefix("# ") {
                card = card.child(
                    text(title)
                        .font(TextStyle::new(16.0, 600.0))
                        .color(self.ink)
                        .wrap_anywhere()
                        .selectable(true),
                );
            } else if let Some(step) = line.strip_prefix("- [ ] ") {
                card = card.child(
                    row()
                        .w_full()
                        .gap(10.0)
                        .child(
                            el().mt(5.0)
                                .size(12.0, 12.0)
                                .radius(3.0)
                                .border(1.3, self.muted),
                        )
                        .child(
                            text(step)
                                .font(BODY)
                                .color(self.ink)
                                .grow(1.0)
                                .shrink()
                                .min_w(0.0)
                                .wrap_anywhere()
                                .selectable(true),
                        ),
                );
            } else {
                card = card.child(text(line).font(BODY).color(self.ink).wrap_anywhere());
            }
        }
        card
    }
}
