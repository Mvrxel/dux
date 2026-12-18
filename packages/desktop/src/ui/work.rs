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

impl Palette {
    pub(super) fn segment(&self, key: &str, title: &str, selected: bool) -> El {
        let mut item = self
            .button(key, title)
            .grow(1.0)
            .w(0.0)
            .h(32.0)
            .radius(16.0)
            .a11y_selected(selected)
            .child(
                self.label(title)
                    .color(if selected { self.ink } else { self.muted }),
            );
        if selected {
            item = item
                .fill(self.selected)
                .hover(self.selected)
                .shadow(1.0, 3.0, self.shadow);
        }
        item
    }

    pub(super) fn panel(
        &self,
        s: &State,
        work: Work,
        width: f32,
        height: f32,
        narrow: bool,
        reduced: bool,
    ) -> El {
        let mut tabs = row().grow(1.0).padding(3.0).radius(19.0).fill(self.track);
        for (key, name, tab) in [
            ("details-tab", "Details", Work::Details),
            ("work", "Work", Work::Tasks),
        ] {
            let active = (tab == Work::Details) == (work == Work::Details);
            tabs = tabs.child(
                self.segment(key, name, active)
                    .on_press(move |s: &mut State| s.open_work(tab)),
            );
        }
        if work == Work::Connection {
            tabs = row()
                .grow(1.0)
                .center_y()
                .gap(6.0)
                .child(
                    self.tool("connection-back", "Back to details", &BACK)
                        .on_press(|s: &mut State| s.open_work(Work::Details)),
                )
                .child(self.label("Connection"));
        }
        let header = row()
            .w_full()
            .center_y()
            .gap(8.0)
            .padding(15.0)
            .child(tabs)
            .child(
                self.tool("close-work", "Close panel", &CLOSE)
                    .autofocus()
                    .on_press(State::close_work),
            );
        let inset = 12.0;
        let panel_width = width - if narrow { 2.0 * inset } else { inset };
        let mut panel = self
            .glass(col(), self.panel)
            .key("work-panel")
            .role("complementary")
            .label("Project details")
            .on_escape(|s: &mut State, _| s.close_work())
            .size(panel_width, height - 2.0 * inset)
            .pin(None, Some(inset), Some(inset), None)
            .radius(27.0)
            .child(header)
            .child(match work {
                Work::Connection => self.connection(s),
                Work::Details => self.details(s, panel_width, height),
                Work::Tasks => self.tasks(s),
                Work::Task(id) => self.task_activity(s, id),
                Work::Activity(id) => match s.page.entries.iter().find(|e| e.run.id == id) {
                    Some(entry) => self.activity(entry),
                    None => self.note("No recent activity").padding(20.0),
                },
            });
        if narrow {
            panel = panel
                .role("dialog")
                .modal(false, State::close_work)
                .focus_return("composer");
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

    pub(super) fn status(&self, state: Status) -> El {
        let (image, tint) = match state {
            Status::AwaitingApproval { .. } => (&REVIEW, self.accent),
            Status::Completed | Status::Approved => (&DONE, self.green),
            Status::Generating
            | Status::Queued
            | Status::Drafted
            | Status::Revising
            | Status::Revised => (&ACTIVITY, self.active),
            Status::Failed => (&REVIEW, self.error),
            _ => (&STOPPED, self.muted),
        };
        icon(image, 17.0).color(tint).help(state.label())
    }

    fn tasks(&self, s: &State) -> El {
        let search = row()
            .w_full()
            .h(38.0)
            .center_y()
            .gap(9.0)
            .px(11.0)
            .radius(13.0)
            .fill(self.surface)
            .focus_within_ring(1.0, -1.0, self.accent.alpha(0.45))
            .child(icon(&SEARCH, 16.0).color(self.muted))
            .child(
                text_input(&s.search, LABEL)
                    .key("search-tasks")
                    .label("Search tasks")
                    .placeholder("Search tasks", self.muted)
                    .caret(self.accent, self.accent.alpha(0.24))
                    .color(self.ink)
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
            let (image, name) = self.task_status(task.state);
            list = list.child(
                self.work_row(&format!("task-open-{id}"), &task.goal, name, image)
                    .on_press(move |s: &mut State| s.open_work(Work::Task(id))),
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
                self.work_row(
                    &format!("open-{id}"),
                    title,
                    run.status.label(),
                    self.status(run.status),
                )
                .on_press(move |s: &mut State| s.open_work(Work::Activity(id))),
            );
        }
        if !has_tasks {
            list = list.child(
                self.note(if query.is_empty() {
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

    fn work_row(&self, key: &str, title: &str, state: &str, image: El) -> El {
        self.button(key, &format!("{title} · {state}"))
            .w_full()
            .h(48.0)
            .fill(self.surface)
            .px(11.0)
            .radius(15.0)
            .gap(11.0)
            .child(image)
            .child(
                self.label(title)
                    .grow(1.0)
                    .min_w(0.0)
                    .shrink()
                    .truncate()
                    .help_when_truncated(title),
            )
    }

    fn task_status(&self, state: TaskState) -> (El, &'static str) {
        let (glyph, tint, name) = match state {
            TaskState::Active => (&ACTIVITY, self.active, "Active"),
            TaskState::Waiting => (&CLOCK, self.muted, "Waiting"),
            TaskState::Blocked => (&REVIEW, self.accent, "Needs input"),
            TaskState::Completed => (&DONE, self.green, "Completed"),
            TaskState::Failed => (&REVIEW, self.error, "Failed"),
            TaskState::Cancelled => (&STOPPED, self.muted, "Cancelled"),
        };
        (icon(glyph, 17.0).color(tint).help(name), name)
    }

    fn task_activity(&self, s: &State, id: i64) -> El {
        let Some(task) = s.page.tasks.iter().find(|t| t.id == id) else {
            return self
                .note("This task is no longer in the current view.")
                .padding(18.0);
        };
        let (status, name) = self.task_status(task.state);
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
                    .color(self.ink)
                    .wrap_anywhere()
                    .selectable(true),
            )
            .child(
                row()
                    .center_y()
                    .gap(7.0)
                    .child(status)
                    .child(self.note(name)),
            );
        if let Some(summary) = &task.summary {
            view = view.child(
                text(summary)
                    .font(LABEL.lh(20.0))
                    .color(self.muted)
                    .wrap_anywhere()
                    .selectable(true),
            );
        }
        view = view.child(
            self.button("toggle-activity", "Activity")
                .expanded(s.show_activity)
                .w_full()
                .h(44.0)
                .fill(self.surface)
                .px(13.0)
                .child(self.label("Activity"))
                .child(spacer())
                .child(
                    icon(&CHEVRON, 15.0)
                        .color(self.muted)
                        .rotate(if s.show_activity {
                            0.0
                        } else {
                            -std::f32::consts::FRAC_PI_2
                        }),
                )
                .on_press(|s: &mut State| s.show_activity = !s.show_activity),
        );
        if !s.show_activity {
            return view;
        }
        if let Some(workflow) = &task.workflow {
            view = view.child(self.label(workflow).truncate());
        }
        for (run, role) in task
            .coordinator
            .iter()
            .map(|r| (*r, "Coordinator"))
            .chain(task.workers.iter().map(|r| (*r, "Worker")))
        {
            let title = format!("Open run #{run}");
            view = view.child(
                self.button(&format!("inspect-{id}-{run}"), &title)
                    .help(role)
                    .w_full()
                    .px(10.0)
                    .fill(self.surface)
                    .child(self.label(&title))
                    .child(spacer())
                    .child(
                        rune::icon(&BACK, 15.0)
                            .rotate(std::f32::consts::PI)
                            .color(self.muted),
                    )
                    .on_press(move |s: &mut State| {
                        s.post(Command::Browse(s.page.space.id, Some(run)))
                    }),
            );
        }
        match &s.inspection {
            Some(Ok(Inspection::Task(detail))) if detail.id == id => self.task_log(view, detail),
            Some(Err(error)) => view.child(self.warning(&error.to_string())),
            _ => view.child(self.note("Loading activity…")),
        }
    }

    fn task_log(&self, mut view: El, task: &Task) -> El {
        for step in &task.steps {
            view = view.child(
                row()
                    .w_full()
                    .center_y()
                    .gap(8.0)
                    .child(self.label(&step.id).shrink().min_w(0.0).truncate())
                    .child(spacer())
                    .child(self.note(&step.state)),
            );
        }
        if !task.events.is_empty() {
            view = view.child(el().w_full().h(1.0).fill(self.edge));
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
                    .child(icon(&ACTIVITY, 15.0).color(self.muted))
                    .child(self.label(&name).shrink().min_w(0.0).truncate())
                    .child(spacer())
                    .child(self.note(&event.source)),
            );
        }
        view
    }

    fn activity(&self, entry: &Entry) -> El {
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
                            .color(self.ink)
                            .wrap_anywhere()
                            .selectable(true),
                    )
                    .child(
                        row()
                            .w_full()
                            .center_y()
                            .gap(8.0)
                            .child(self.status(run.status))
                            .child(self.note(&format!("Run #{}", run.id))),
                    ),
            )
            .child(el().w_full().h(1.0).fill(self.edge));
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
                            .child(icon(&ACTIVITY, 15.0).color(self.muted))
                            .child(self.label(&event.actor).truncate())
                            .child(spacer())
                            .child(self.note(time)),
                    )
                    .child(
                        text(&event.text)
                            .pl(14.0)
                            .font(LABEL.lh(20.0))
                            .color(self.muted)
                            .wrap_anywhere()
                            .selectable(true),
                    ),
            );
        }
        log
    }
}
