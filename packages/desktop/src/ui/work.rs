use super::*;
use dux_protocol::{Entry, Status, Task, TaskState};
use rune::{Curve, Easing, Transition};

pub(super) fn task_for<'a>(s: &'a State, entry: &Entry) -> Option<&'a Task> {
    let run = &entry.run;
    s.page.tasks.iter().find(|task| {
        task.coordinator == Some(run.id)
            || task.workers.contains(&run.id)
            || run
                .chat
                .as_ref()
                .is_some_and(|chat| chat.messages.iter().any(|m| m.id == task.origin))
    })
}

pub(super) fn panel(
    s: &State,
    work: Work,
    width: f32,
    height: f32,
    narrow: bool,
    reduced: bool,
) -> El {
    let mut tabs = row().w_full().center().gap(4.0).pb(18.0);
    let activity_tab = match work {
        Work::Task(_) | Work::Activity(_) => work,
        _ => s
            .page
            .entries
            .last()
            .and_then(|entry| task_for(s, entry))
            .map_or(Work::Activity(None), |task| Work::Task(task.id)),
    };
    for (key, name, tab) in [
        ("details-tab", "Details", Work::Details),
        ("work", "Work", Work::Tasks),
        ("activity-tab", "Activity", activity_tab),
    ] {
        let active = tab == work;
        let mut item = button(key, name)
            .px(12.0)
            .a11y_selected(active)
            .child(label(name).color(color(if active { INK } else { MUTED })))
            .on_press(move |s: &mut State| s.work = Some(tab));
        if active {
            item = item.fill(color(EDGE));
        }
        tabs = tabs.child(item);
    }
    let compact = height < 590.0;
    let project = s
        .directory
        .file_name()
        .unwrap_or(s.directory.as_os_str())
        .to_string_lossy();
    let identity = if compact {
        row()
            .h(56.0)
            .gap(8.0)
            .center()
            .px(54.0)
            .w_full()
            .child(icon(&LOGO, 25.0))
            .child(label(&project).shrink().min_w(0.0).elide_middle())
    } else {
        col()
            .w_full()
            .items_center()
            .pt(25.0)
            .pb(16.0)
            .gap(9.0)
            .px(32.0)
            .child(icon(&LOGO, 46.0))
            .child(
                text(project.as_ref())
                    .font(TextStyle::new(18.0, 600.0))
                    .color(color(INK))
                    .elide_middle(),
            )
    };
    let inset = if narrow { 0.0 } else { 12.0 };
    let mut panel = col()
        .key("work-panel")
        .role("complementary")
        .label("Project details")
        .on_escape(|s: &mut State, _| s.close_work())
        .size(width - inset, height - 2.0 * inset)
        .pin(None, Some(inset), Some(inset), None)
        .fill(color(PANEL))
        .child(identity)
        .child(
            tool("close-work", "Close panel", &CLOSE)
                .pin(None, Some(12.0), Some(12.0), None)
                .autofocus()
                .on_press(State::close_work),
        )
        .child(tabs)
        .child(match work {
            Work::Details => details::view(s, width - inset, height),
            Work::Tasks => tasks(s),
            Work::Task(id) => task_activity(s, id),
            Work::Activity(id) => {
                let entry = match id {
                    Some(id) => s.page.entries.iter().find(|e| e.run.id == id),
                    None => s.page.entries.last(),
                };
                match entry {
                    Some(entry) => activity(entry),
                    None => note("No recent activity").padding(20.0),
                }
            }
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
    for task in &s.page.tasks {
        if !task.goal.to_lowercase().contains(&query) {
            continue;
        }
        has_tasks = true;
        let id = task.id;
        let (image, name) = task_status(task.state);
        list = list.child(
            work_row(&format!("task-open-{id}"), &task.goal, name, image)
                .on_press(move |s: &mut State| s.work = Some(Work::Task(id))),
        );
    }
    for entry in s.page.entries.iter().rev() {
        let run = &entry.run;
        if task_for(s, entry).is_some() || !run.task.to_lowercase().contains(&query) {
            continue;
        }
        has_tasks = true;
        let id = run.id;
        let title = match run.task.split_once(';') {
            Some((goal, _)) if run.chat.is_none() && !goal.is_empty() => goal,
            _ => &run.task,
        };
        list = list.child(
            work_row(
                &format!("open-{id}"),
                title,
                run.status.label(),
                status(run.status),
            )
            .on_press(move |s: &mut State| s.work = Some(Work::Activity(Some(id)))),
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

fn work_row(key: &str, title: &str, state: &str, image: El) -> El {
    button(key, &format!("{title} · {state}"))
        .w_full()
        .h(43.0)
        .px(11.0)
        .radius(12.0)
        .gap(11.0)
        .child(image)
        .child(
            label(title)
                .grow(1.0)
                .min_w(0.0)
                .shrink()
                .truncate()
                .help_when_truncated(title),
        )
}

fn task_status(state: TaskState) -> (El, &'static str) {
    let (glyph, tint, name) = match state {
        TaskState::Active => (&ACTIVITY, 0x8dbbfa, "Active"),
        TaskState::Waiting => (&CLOCK, MUTED, "Waiting"),
        TaskState::Blocked => (&REVIEW, ACCENT, "Needs input"),
        TaskState::Completed => (&DONE, GREEN, "Completed"),
        TaskState::Failed => (&REVIEW, ERROR, "Failed"),
        TaskState::Cancelled => (&STOPPED, MUTED, "Cancelled"),
    };
    (icon(glyph, 17.0).color(color(tint)).help(name), name)
}

fn task_activity(s: &State, id: i64) -> El {
    let Some(task) = s.page.tasks.iter().find(|t| t.id == id) else {
        return note("This task is no longer in the current view.").padding(18.0);
    };
    let (icon, name) = task_status(task.state);
    let mut view = col()
        .key(format!("task-activity-{id}"))
        .w_full()
        .grow(1.0)
        .shrink()
        .min_h(0.0)
        .scroll(ScrollSpec::default())
        .px(19.0)
        .pb(20.0)
        .gap(13.0)
        .child(
            text(&task.goal)
                .font(TextStyle::new(17.0, 600.0).lh(23.0))
                .color(color(INK))
                .wrap_anywhere()
                .selectable(true),
        )
        .child(
            row()
                .center_y()
                .gap(7.0)
                .child(icon)
                .child(note(&format!("{name} · Task #{id}"))),
        );
    if let Some(summary) = &task.summary {
        view = view.child(
            text(summary)
                .font(LABEL.lh(20.0))
                .color(color(MUTED))
                .wrap_anywhere()
                .selectable(true),
        );
    }
    if let Some(workflow) = &task.workflow {
        view = view.child(label(workflow).truncate());
    }
    for (run, role) in task
        .coordinator
        .iter()
        .map(|r| (*r, "Coordinator"))
        .chain(task.workers.iter().map(|r| (*r, "Worker")))
    {
        let title = format!("{role} #{run}");
        view = view.child(
            button(&format!("inspect-{id}-{run}"), &title)
                .w_full()
                .px(10.0)
                .fill(color(SURFACE))
                .child(label(&title))
                .child(spacer())
                .child(
                    rune::icon(&BACK, 15.0)
                        .rotate(std::f32::consts::PI)
                        .color(color(MUTED)),
                )
                .on_press(move |s: &mut State| s.post(Command::Browse(s.page.space.id, Some(run)))),
        );
    }
    match &s.inspection {
        Some(Ok(Inspection::Task(detail))) if detail.id == id => task_log(view, detail),
        Some(Err(error)) => view.child(warning(&error.to_string())),
        _ => view.child(note("Loading activity…")),
    }
}

fn task_log(mut view: El, task: &Task) -> El {
    for step in &task.steps {
        view = view.child(
            row()
                .w_full()
                .center_y()
                .gap(8.0)
                .child(label(&step.id).shrink().min_w(0.0).truncate())
                .child(spacer())
                .child(note(&step.state)),
        );
    }
    if !task.events.is_empty() {
        view = view.child(el().w_full().h(1.0).fill(color(EDGE)));
    }
    for event in task.events.iter().rev() {
        let mut name = event.kind.replace(['.', '_'], " ");
        if let Some(first) = name.get_mut(..1) {
            first.make_ascii_uppercase();
        }
        view = view.child(
            row()
                .key(format!("task-event-{}", event.id))
                .w_full()
                .center_y()
                .gap(8.0)
                .child(el().size(6.0, 6.0).radius(3.0).fill(color(ACCENT)))
                .child(label(&name).shrink().min_w(0.0).truncate())
                .child(spacer())
                .child(note(&event.source)),
        );
    }
    view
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
                        .child(note(&format!("Run #{}", run.id))),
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
