use super::*;
use dux_protocol::{ActivityKind, Control, Decision, Entry, Message, Role, Status, workflow};

pub(super) fn messages(s: &State, width: f32) -> El {
    let mut list = col().w_full().max_w(804.0).px(18.0).py(10.0).gap(24.0);
    let room = (width.min(804.0) - 36.0).max(200.0);
    let id = s.page.space.id;
    if let Some(previous) = s.page.previous {
        list = list.child(
            row().w_full().center().child(
                button("earlier", "Earlier tasks")
                    .px(12.0)
                    .child(note("Earlier tasks"))
                    .on_press(move |s: &mut State| s.post(Command::Browse(id, Some(previous)))),
            ),
        );
    }
    for entry in &s.page.entries {
        list = list.child(conversation(s, entry, room));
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
        .child(list)
}

fn bubble(value: &str, user: bool, width: f32) -> El {
    let line = row().w_full();
    let line = if user { line.justify_end() } else { line };
    line.child(content(value, user, width))
}

fn content(value: &str, user: bool, width: f32) -> El {
    col()
        .max_w(width)
        .radius(17.0)
        .px(14.0)
        .py(10.0)
        .fill(color(if user { 0x30353e } else { SURFACE }))
        .child(
            text(value)
                .font(BODY)
                .color(color(INK))
                .wrap_anywhere()
                .selectable(true),
        )
}

fn public_message(message: &Message, value: &str, width: f32) -> El {
    let id = message.id;
    let excerpt = value
        .lines()
        .next()
        .unwrap_or(value)
        .chars()
        .take(80)
        .collect::<String>();
    let reply = tool(&format!("quote-{id}"), "Reply to message", &REPLY)
        .help("Reply to message")
        .group_opacity(0.0, 1.0)
        .on_press(move |s: &mut State, tx: &mut Tx| {
            s.reply = Some(Reply::Quote(id, excerpt.clone()));
            tx.focus("composer", false);
        });
    let line = row()
        .key(format!("message-{id}"))
        .w_full()
        .center_y()
        .gap(4.0)
        .hover_group();
    let user = message.role == Role::User;
    let body = content(value, user, width);
    if user {
        line.justify_end().child(reply).child(body)
    } else {
        line.child(body).child(reply)
    }
}

fn conversation(s: &State, entry: &Entry, room: f32) -> El {
    let run = &entry.run;
    let id = run.id;
    let width = room * if room < 490.0 { 1.0 } else { 0.75 };
    let mut body = col().w_full().gap(12.0).key(format!("task-{id}"));
    if let Some(chat) = &run.chat {
        let public = s
            .page
            .messages
            .iter()
            .map(|p| &p.message)
            .filter(|m| m.run_id == id);
        // Workflow notifications can be published after the original run has finished.
        let extra = public
            .clone()
            .filter(|m| !chat.messages.iter().any(|c| c.id == m.id));
        for message in chat
            .messages
            .iter()
            .chain(extra)
            .filter(|m| !m.text.is_empty())
        {
            if public.clone().any(|m| m.id == message.id) {
                let value = s
                    .page
                    .tasks
                    .iter()
                    .find(|t| t.origin == message.id && run.workflow == workflow::SCRIPT)
                    .map_or(message.text.as_str(), |task| task.goal.as_str());
                body = body.child(public_message(message, value, width.min(room - 36.0)));
            } else {
                body = body.child(
                    bubble(&message.text, message.role == Role::User, width)
                        .key(format!("message-{}", message.id)),
                );
            }
        }
        if let Some(error) = &chat.error {
            body = body.child(bubble(error, false, width).key(format!("failure-{id}")));
        }
    } else {
        body = body.child(bubble(&run.task, true, width));
        for change in entry
            .activity
            .iter()
            .filter(|a| a.kind == ActivityKind::Steered)
        {
            body =
                body.child(bubble(&change.text, true, width).key(format!("steer-{}", change.id)));
        }
    }
    if !run.draft.is_empty() {
        if run.chat.is_none() && matches!(run.status, Status::Approved | Status::Rejected) {
            let expanded = s.expanded_handoff == Some(id);
            let description = format!("{} handoff", run.status.label());
            let summary = row()
                .key(format!("draft-{id}"))
                .center_y()
                .gap(4.0)
                .child(
                    button(&format!("toggle-{id}"), &description)
                        .help(&description)
                        .help_above()
                        .expanded(expanded)
                        .gap(7.0)
                        .px(10.0)
                        .fill(if run.status == Status::Approved {
                            color(GREEN).alpha(0.10)
                        } else {
                            color(SURFACE)
                        })
                        .child(work::status(run.status))
                        .child(label("handoff.md"))
                        .child(
                            icon(&CHEVRON, 14.0)
                                .color(color(MUTED))
                                .rotate(if expanded { std::f32::consts::PI } else { 0.0 }),
                        )
                        .on_press(move |s: &mut State| {
                            s.expanded_handoff = (!expanded).then_some(id);
                        }),
                )
                .child(activity(s, entry));
            body = body.child(summary);
            if expanded {
                body = body.child(draft(entry, width).key(format!("contents-{id}")));
            }
            return body;
        }
        return body.child(
            draft(entry, width)
                .key(format!("draft-{id}"))
                .child(actions(s, entry).pt(4.0)),
        );
    }
    body.child(actions(s, entry))
}

fn activity(s: &State, entry: &Entry) -> El {
    let id = entry.run.id;
    let panel =
        work::task_for(s, entry).map_or(Work::Activity(Some(id)), |task| Work::Task(task.id));
    tool(&format!("updates-{id}"), "Show activity", &CLOCK)
        .help("Show activity")
        .on_press(move |s: &mut State| s.work = Some(panel))
}

fn actions(s: &State, entry: &Entry) -> El {
    let run = &entry.run;
    let id = run.id;
    let space = s.page.space.id;
    let pending = matches!(run.status, Status::AwaitingApproval { .. });
    let mut actions = row()
        .key(format!("actions-{id}"))
        .w_full()
        .center_y()
        .gap(4.0);
    if let Status::AwaitingApproval { approval } = run.status {
        // Rune dispatches release to the current handler for the pressed key. A
        // replacement draft must never inherit a press from the preceding one.
        for (allow, title) in [(true, "Approve"), (false, "Reject")] {
            actions = actions.child(
                button(&format!("{}-{id}-{approval}", title.to_lowercase()), title)
                    .px(13.0)
                    .fill(if allow {
                        color(ACCENT)
                    } else {
                        Color::TRANSPARENT
                    })
                    .hover(color(if allow { ACCENT_HOVER } else { EDGE }))
                    .child(label(title).color(color(if allow { BACKGROUND } else { MUTED })))
                    .on_press(move |s: &mut State| {
                        s.post(Command::Decide(id, Decision { approval, allow }))
                    })
                    .disabled(s.pending || (allow && run.draft.is_empty())),
            );
        }
    } else if run.status.can_steer() {
        actions = actions.child(note("Working…"));
    } else if run.status != Status::Completed {
        actions = actions
            .child(work::status(run.status))
            .child(note(run.status.label()));
    }
    if !run.draft.is_empty() {
        actions = actions.child(spacer());
    }
    actions = actions.child(activity(s, entry));
    if run.workflow != workflow::SCRIPT && run.workflow != workflow::CHAT && run.status.can_steer()
    {
        actions = actions.child(
            tool(&format!("reply-{id}"), "Reply to task", &REPLY)
                .help("Reply to task")
                .on_press(move |s: &mut State, tx: &mut Tx| {
                    s.reply = Some(Reply::Steer(id));
                    tx.focus("composer", false);
                }),
        );
    }
    if let Some(chat) = &run.chat {
        let attempt = chat.attempt_id;
        if run.status == Status::Generating || pending {
            actions = actions.child(
                button(&format!("stop-{id}-{attempt}"), "Stop")
                    .px(8.0)
                    .child(note("Stop"))
                    .on_press(move |s: &mut State| {
                        s.post(Command::Cancel(space, id, Control::new(attempt)))
                    }),
            );
        } else if run.workflow != workflow::SCRIPT && run.status.can_resume() {
            actions = actions.child(
                button(&format!("resume-{id}-{attempt}"), "Resume")
                    .px(8.0)
                    .child(note("Resume"))
                    .on_press(move |s: &mut State| {
                        s.post(Command::Resume(space, id, Control::new(attempt)))
                    }),
            );
        }
    }
    actions
}

fn draft(entry: &Entry, width: f32) -> El {
    let run = &entry.run;
    let mut card = col()
        .w(width)
        .gap(9.0)
        .pt(15.0)
        .px(16.0)
        .pb(12.0)
        .radius(17.0)
        .fill(color(PANEL))
        .border(1.0, color(EDGE));
    if run.chat.is_some() {
        return card.child(label("Requested operation")).child(
            text(&run.draft)
                .font(SMALL.mono())
                .color(color(INK))
                .wrap_anywhere()
                .selectable(true),
        );
    }
    for line in run.draft.lines().filter(|line| !line.is_empty()) {
        if let Some(title) = line.strip_prefix("# ") {
            card = card.child(
                text(title)
                    .font(TextStyle::new(16.0, 600.0))
                    .color(color(INK))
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
                            .border(1.3, color(MUTED)),
                    )
                    .child(
                        text(step)
                            .font(BODY)
                            .color(color(INK))
                            .grow(1.0)
                            .shrink()
                            .min_w(0.0)
                            .wrap_anywhere()
                            .selectable(true),
                    ),
            );
        } else {
            card = card.child(text(line).font(BODY).color(color(INK)).wrap_anywhere());
        }
    }
    card
}
