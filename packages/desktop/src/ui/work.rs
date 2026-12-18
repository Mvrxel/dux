use super::*;
use dux_protocol::{Entry, Status};
use rune::{Curve, Easing, Transition};

pub(super) fn panel(
    s: &State,
    work: Work,
    width: f32,
    height: f32,
    narrow: bool,
    reduced: bool,
) -> El {
    let entry = match work {
        Work::Tasks => None,
        Work::Activity(id) => s.page.entries.iter().find(|e| e.run.id == id),
    };
    let mut bar = row().w_full().h(58.0).center_y().gap(8.0).px(14.0);
    bar = if entry.is_some() {
        bar.child(
            tool("all-tasks", "Back to Work", &BACK)
                .on_press(|s: &mut State| s.work = Some(Work::Tasks)),
        )
        .child(label("Activity"))
    } else {
        bar.child(
            label("Work")
                .font(TextStyle::new(16.0, 600.0).tracking(-0.25))
                .pl(6.0),
        )
    };
    let inset = if narrow { 0.0 } else { 12.0 };
    let mut panel = col()
        .key("work-panel")
        .role("complementary")
        .label("Work")
        .on_escape(|s: &mut State, _| s.close_work())
        .size(width - inset, height - 2.0 * inset)
        .pin(None, Some(inset), Some(inset), None)
        .fill(color(PANEL))
        .child(
            bar.child(spacer()).child(
                tool("close-work", "Close Work", &CLOSE)
                    .autofocus()
                    .on_press(State::close_work),
            ),
        )
        .child(if let Some(entry) = entry {
            activity(entry)
        } else {
            tasks(s)
        });
    if narrow {
        panel = panel
            .role("dialog")
            .modal(false, State::close_work)
            .focus_return("composer");
    } else {
        panel = panel.radius(21.0).border(1.0, color(EDGE));
    }
    if !reduced {
        panel = panel
            .transition(Transition::offset(width, 0.0))
            .transition_motion(
                Curve::tween(0.24, Easing::EASE_OUT),
                Curve::tween(0.20, Easing::EASE_OUT),
            );
    }
    panel
}

pub(super) fn status(state: Status) -> El {
    let (image, tint) = match state {
        Status::AwaitingApproval { .. } => (&REVIEW, ACCENT),
        Status::Completed | Status::Approved => (&DONE, GREEN),
        Status::Generating
        | Status::Queued
        | Status::Drafted
        | Status::Revising
        | Status::Revised => (&ACTIVITY, 0x8dbbfa),
        Status::Failed => (&REVIEW, ERROR),
        _ => (&STOPPED, MUTED),
    };
    icon(image, 17.0).color(color(tint)).help(state.label())
}

fn tasks(s: &State) -> El {
    let search = row()
        .w_full()
        .h(38.0)
        .center_y()
        .gap(9.0)
        .px(11.0)
        .radius(13.0)
        .fill(color(SURFACE))
        .focus_within_ring(1.0, -1.0, color(ACCENT).alpha(0.45))
        .child(icon(&SEARCH, 16.0).color(color(MUTED)))
        .child(
            text_input(&s.search, LABEL)
                .key("search-tasks")
                .label("Search tasks")
                .placeholder("Search tasks", color(MUTED))
                .caret(color(ACCENT), color(ACCENT).alpha(0.24))
                .color(color(INK))
                .single_line()
                .h(20.0)
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .on_edit(|s: &mut State| &mut s.search),
        );
    let query = s.search.text.trim().to_lowercase();
    let mut list = col()
        .key("work-list")
        .w_full()
        .grow(1.0)
        .shrink()
        .min_h(0.0)
        .scroll(ScrollSpec::default())
        .gap(3.0)
        .pb(12.0);
    let mut has_tasks = false;
    for entry in s.page.entries.iter().rev() {
        let run = &entry.run;
        if !run.task.to_lowercase().contains(&query) {
            continue;
        }
        has_tasks = true;
        let id = run.id;
        let title = match run.task.split_once(';') {
            Some((goal, _)) if run.chat.is_none() && !goal.is_empty() => goal,
            _ => &run.task,
        };
        let accessible = format!("{} · {}", title, run.status.label());
        list = list.child(
            button(&format!("open-{id}"), &accessible)
                .w_full()
                .h(43.0)
                .px(11.0)
                .radius(12.0)
                .gap(11.0)
                .child(status(run.status))
                .child(
                    label(title)
                        .grow(1.0)
                        .min_w(0.0)
                        .shrink()
                        .truncate()
                        .help_when_truncated(title),
                )
                .on_press(move |s: &mut State| s.work = Some(Work::Activity(id))),
        );
    }
    if !has_tasks {
        list = list.child(
            note(if query.is_empty() {
                "New tasks will appear here."
            } else {
                "No matching tasks"
            })
            .padding(10.0),
        );
    }
    col()
        .key("tasks")
        .w_full()
        .grow(1.0)
        .shrink()
        .min_h(0.0)
        .px(14.0)
        .gap(12.0)
        .child(search)
        .child(list)
}

fn activity(entry: &Entry) -> El {
    let run = &entry.run;
    let mut log = col()
        .key(format!("events-{}", run.id))
        .w_full()
        .grow(1.0)
        .shrink()
        .min_h(0.0)
        .scroll(ScrollSpec::default())
        .px(20.0)
        .pb(18.0)
        .gap(18.0)
        .child(
            col()
                .w_full()
                .gap(10.0)
                .child(
                    text(&run.task)
                        .font(TextStyle::new(17.0, 600.0).lh(23.0))
                        .color(color(INK))
                        .wrap_anywhere()
                        .selectable(true),
                )
                .child(
                    row()
                        .w_full()
                        .center_y()
                        .gap(8.0)
                        .child(status(run.status))
                        .child(note(&format!("Task #{}", run.id))),
                ),
        )
        .child(el().w_full().h(1.0).fill(color(EDGE)));
    for event in &entry.activity {
        if event.kind == dux_protocol::ActivityKind::Started && event.text == run.task {
            continue;
        }
        let time = event.at.get(11..16).unwrap_or(&event.at);
        log = log.child(
            col()
                .key(format!("event-{}", event.id))
                .w_full()
                .gap(5.0)
                .child(
                    row()
                        .w_full()
                        .center_y()
                        .gap(8.0)
                        .child(el().size(6.0, 6.0).radius(3.0).fill(color(ACCENT)))
                        .child(label(&event.actor).truncate())
                        .child(spacer())
                        .child(note(time)),
                )
                .child(
                    text(&event.text)
                        .pl(14.0)
                        .font(LABEL.lh(20.0))
                        .color(color(MUTED))
                        .wrap_anywhere()
                        .selectable(true),
                ),
        );
    }
    log
}
