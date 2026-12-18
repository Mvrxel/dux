use super::*;
use dux_protocol::{ActivityKind, Control, Decision, Entry, Message, Role, Status, workflow};

/// Whether `message` is another reply in the turn that produced `prior`.
fn follows(prior: &Message, message: &Message) -> bool {
    prior.role == Role::Assistant
        && message.role == Role::Assistant
        && prior.run_id == message.run_id
}

impl Palette {
    pub(super) fn messages(&self, s: &State, width: f32, reduced: bool) -> El {
        let mut list = col().w_full().max_w(808.0).px(24.0).py(12.0).gap(36.0);
        let room = (width.min(808.0) - 48.0).max(200.0);
        let id = s.page.space.id;
        if let Some(previous) = s.page.previous {
            list = list.child(
                row().w_full().center().child(
                    self.button("earlier", "Earlier tasks")
                        .px(12.0)
                        .child(self.note("Earlier tasks"))
                        .on_press(move |s: &mut State| s.post(Command::Browse(id, Some(previous)))),
                ),
            );
        }
        if s.personal && s.page.focus.is_none() {
            list = self.timeline(s, list.gap(12.0), room, reduced);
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
            .child(spacer())
    }

    fn timeline(&self, s: &State, mut list: El, room: f32, reduced: bool) -> El {
        let width = (room - 36.0).min(room * 0.8);
        let mut last: Option<&Message> = None;
        for part in &s.page.messages {
            let message = &part.message;
            // A reply names its question only when the two are apart. A second message in
            // the same turn follows the first without repeating it.
            if let Some(id) = message.reply_to
                && last.is_none_or(|prior| prior.id != id && prior.reply_to != Some(id))
                && let Some(origin) = s.page.messages.iter().find(|p| p.message.id == id)
            {
                let excerpt = origin
                    .message
                    .text
                    .lines()
                    .next()
                    .unwrap_or_default()
                    .chars()
                    .take(78)
                    .collect::<String>();
                let space = s.page.space.id;
                let target = origin.message.run_id;
                list = list.child(
                    self.button(&format!("origin-{}", message.id), "Open original message")
                        .gap(7.0)
                        .px(9.0)
                        .max_w(width)
                        .child(icon(&REPLY, 14.0).color(self.muted))
                        .child(self.note(&excerpt).min_w(0.0).shrink().truncate())
                        .on_press(move |s: &mut State| {
                            s.post(Command::Browse(space, Some(target)))
                        }),
                );
            }
            let continued = last.is_some_and(|prior| follows(prior, message));
            let text = &message.text;
            list = list.child(self.public_message(workflow::CHAT, message, text, width, continued));
            last = Some(message);
        }
        let mut replying_above = last.filter(|m| m.role == Role::Assistant).map(|m| m.run_id);
        for entry in &s.page.entries {
            let run = &entry.run;
            if run.status == Status::Completed {
                continue;
            }
            let continued = replying_above == Some(run.id);
            if let Some(live) = self.live(entry, width, continued, reduced) {
                list = list.child(live);
            }
            replying_above = None;
            if let Some(reason) = run.chat.as_ref().and_then(|chat| chat.error.as_ref()) {
                list = list.child(self.warning(reason));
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

    fn bubble(&self, value: &str, user: bool, width: f32) -> El {
        let line = row().w_full();
        let line = if user { line.justify_end() } else { line };
        line.child(self.content(value, user, width))
    }

    pub(super) fn content(&self, value: &str, user: bool, width: f32) -> El {
        self.shell(user, width).child(
            text(value)
                .font(BODY)
                .color(if user { self.outgoing_ink } else { self.ink })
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
        continued: bool,
    ) -> El {
        let id = message.id;
        let excerpt = value
            .lines()
            .next()
            .unwrap_or(value)
            .chars()
            .take(80)
            .collect::<String>();
        let reply = self
            .tool(&format!("quote-{id}"), "Reply to message", &REPLY)
            .help("Reply to message")
            .group_opacity(0.0, 1.0)
            .on_press(move |s: &mut State, tx: &mut Tx| {
                s.reply = Some(Reply::Quote(id, excerpt.clone()));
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
            self.content(value, true, width)
        } else {
            self.answer(kind, message, width, false)
        };
        if continued {
            body = body.corners(reply::CONTINUED);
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
            let public = s
                .page
                .messages
                .iter()
                .map(|p| &p.message)
                .filter(|m| m.run_id == id);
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
            let mut previous_reply = false;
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
                    let reply = message.role == Role::Assistant;
                    body = body.child(self.public_message(
                        &run.workflow,
                        message,
                        value,
                        width.min(room - 36.0),
                        reply && previous_reply,
                    ));
                    previous_reply = reply;
                } else {
                    previous_reply = false;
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
            if let Some(live) = self.live(entry, width, previous_reply, reduced) {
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
            .radius(17.0)
            .fill(self.panel)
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
