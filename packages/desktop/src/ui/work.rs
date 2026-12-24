//! The side panel: work grouped by state, one task, one run, and settings.

use super::*;
use crate::session::TaskAction;
use dux_protocol::operation::describe;
use dux_protocol::{
    ActivityKind, Control, Entry, Helper, Role, RunId, Status, Task, TaskState, workflow,
};
use rune::{Curve, Easing, Transition};
use rune_kit::Markdown;
use std::time::{SystemTime, UNIX_EPOCH};

const VIEWER_BAR: f32 = 44.0;
const STRONG: TextStyle = TextStyle::new(13.0, 580.0).lh(19.0);
const READ: TextStyle = TextStyle::new(13.0, 430.0).lh(20.0);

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

fn running(status: Status) -> bool {
    matches!(
        status,
        Status::Generating | Status::Queued | Status::Drafted | Status::Revising | Status::Revised
    )
}

/// How long ago the server started this, in the largest unit that fits.
fn elapsed(since: Option<i64>) -> Option<String> {
    let start = u64::try_from(since?).ok()?;
    let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs();
    let minutes = now.saturating_sub(start) / 60;
    Some(match minutes {
        0 => "now".into(),
        1..=59 => format!("{minutes} min"),
        60..=1439 => format!("{} h", minutes / 60),
        _ => format!("{} d", minutes / 1440),
    })
}

/// The same distance in time as part of a sentence.
pub(super) fn ago(since: i64) -> Option<String> {
    elapsed(Some(since)).map(|time| match time.as_str() {
        "now" => "just now".into(),
        _ => format!("{time} ago"),
    })
}

/// A saved name as the user reads it.
pub(super) fn title_of(name: &str) -> String {
    dux_protocol::automation::title(name)
}

/// A workflow is known by its name, other work by its goal.
fn heading(task: &Task) -> String {
    match &task.workflow {
        Some(workflow) if task.goal == format!("Run {workflow}") => title_of(workflow),
        _ => task.goal.clone(),
    }
}

/// One line about what a helper is doing or how it ended.
pub(super) fn doing(helper: &Helper) -> String {
    match helper.status {
        Status::Generating => helper
            .operation
            .as_deref()
            .map_or_else(|| "Thinking".into(), |label| describe(label, true)),
        Status::Queued => "Waiting for an answer".into(),
        Status::Completed => helper
            .result
            .as_ref()
            .map(|text| {
                text.replace(['*', '`', '#'], "")
                    .trim()
                    .trim_matches('"')
                    .to_owned()
            })
            .filter(|text| !text.is_empty())
            .unwrap_or_else(|| "Done".into()),
        Status::AwaitingApproval { .. } => "Waiting for you".into(),
        other => other.label().into(),
    }
}

/// What the coordinator did last. Its own words stay private.
fn lead_line(lead: &Helper) -> String {
    let live = lead.status == Status::Generating;
    match (&lead.operation, lead.status) {
        (Some(label), Status::Generating | Status::Completed) => describe(label, live),
        _ => doing(lead),
    }
}

fn progress(task: &Task) -> String {
    if !task.state.terminal()
        && let Some(step) = super::steps::current(task)
    {
        return step;
    }
    let (total, done) = if task.steps.is_empty() {
        let done = task
            .helpers
            .iter()
            .filter(|h| h.status == Status::Completed);
        (task.helpers.len(), done.count())
    } else {
        let done = task.steps.iter().filter(|s| s.state == "completed");
        (task.steps.len(), done.count())
    };
    match (task.state, total) {
        (TaskState::Completed, _) => "Done".into(),
        (TaskState::Failed, _) => "Failed".into(),
        (TaskState::Cancelled, _) => "Stopped".into(),
        (TaskState::Blocked, _) => task.summary.clone().unwrap_or_else(|| "Paused".into()),
        (TaskState::Waiting, 0) if !task.waits.is_empty() => "Waiting".into(),
        (TaskState::Active, 0) => task.lead.as_ref().map_or_else(|| "Working".into(), doing),
        (_, 0) => "Working".into(),
        _ if done == total => "Putting the results together".into(),
        _ => format!("{done} of {total} done"),
    }
}

impl Palette {
    pub(super) fn segment(&self, key: &str, title: &str, selected: bool) -> El {
        let mut item = self
            .button(key, title)
            .grow(1.0)
            .w(0.0)
            .h(28.0)
            .a11y_selected(selected)
            .child(
                self.label(title)
                    .color(if selected { self.ink } else { self.muted }),
            );
        if selected {
            item = item.fill(self.selected).hover(self.selected);
        }
        item
    }

    fn viewers(&self, work: Work) -> El {
        let mut bar = row()
            .role("tablist")
            .label("Project viewers")
            .w_full()
            .h(VIEWER_BAR)
            .px(12.0)
            .pb(10.0)
            .gap(4.0);
        for (key, title, hint, glyph, target) in [
            (
                "work-files",
                "Files",
                "Changes and documents",
                &FOLDER,
                Work::Files,
            ),
            (
                "open-pull-request",
                "PR",
                "Pull request and checks",
                &pull_request::PULL,
                Work::PullRequest,
            ),
            (
                "open-preview",
                "Preview",
                "Web preview",
                &preview::GLOBE,
                Work::Preview,
            ),
        ] {
            let active = work == target;
            bar = bar.child(
                self.button(key, hint)
                    .role("tab")
                    .a11y_selected(active)
                    .help(hint)
                    .grow(1.0)
                    .w(0.0)
                    .h(34.0)
                    .gap(6.0)
                    .radius(12.0)
                    .fill(if active { self.selected } else { self.track })
                    .child(icon(glyph, 15.0).color(if active { self.accent } else { self.muted }))
                    .child(self.label(title))
                    .on_press(move |s: &mut State| s.open_work(target)),
            );
        }
        bar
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
        let inner = if narrow { width - 2.0 * GAP } else { width };
        let mut header = row().w_full().h(52.0).center_y().gap(4.0).pl(20.0).pr(11.0);
        let back = |key: &str, title: &str, to: Work| {
            self.button(key, title)
                .ml(-8.0)
                .px(8.0)
                .gap(6.0)
                .shrink()
                .min_w(0.0)
                .child(icon(&BACK, 13.0).color(self.muted))
                .child(self.label(title).color(self.muted).truncate())
                .on_press(move |s: &mut State| s.open_work(to))
        };
        let tab = |key: &str, title: &str, to: Work, count: usize| {
            let on = work == to;
            let mut tab = self
                .button(key, title)
                .role("tab")
                .a11y_selected(on)
                .px(10.0)
                .gap(7.0)
                .child(
                    text(title)
                        .font(STRONG)
                        .color(if on { self.ink } else { self.muted }),
                )
                .on_press(move |s: &mut State| s.open_work(to));
            if count > 0 {
                tab = tab.child(self.note(&count.to_string()));
            }
            if on {
                tab.fill(self.selected).hover(self.selected)
            } else {
                tab
            }
        };
        let open = s.page.tasks.iter().filter(|t| !t.state.terminal()).count();
        let parent = match work {
            Work::Activity(id) => s
                .page
                .tasks
                .iter()
                .find(|t| t.workers.contains(&id) || t.coordinator == Some(id)),
            _ => None,
        };
        header = header.child(match (work, parent) {
            (Work::Connection, _) => back("connection-back", "Settings", Work::Details),
            (Work::Activity(_), Some(task)) => {
                back("work-back", &heading(task), Work::Task(task.id))
            }
            (
                Work::Activity(_) | Work::Task(_) | Work::Preview | Work::Files | Work::PullRequest,
                _,
            ) => back("work-back", "Work", Work::Tasks),
            (Work::Details, _) => text("Settings").font(TITLE).color(self.ink),
            (Work::NeedsYou, _) => text("Needs you").font(TITLE).color(self.ink),
            (Work::Tasks | Work::Automations, _) => row()
                .role("tablist")
                .label("Work and automations")
                .ml(-10.0)
                .gap(2.0)
                .child(tab("tab-work", "Work", Work::Tasks, open))
                .child(tab("tab-automations", "Automations", Work::Automations, 0)),
        });
        header = header.child(spacer());
        if !narrow {
            let (title, image) = if s.panel_expanded {
                ("Restore panel", &RESTORE)
            } else {
                ("Expand panel", &EXPAND)
            };
            header = header.child(
                self.tool("expand-work", title, image)
                    .help(title)
                    .expanded(s.panel_expanded)
                    .on_press(|s: &mut State| s.panel_expanded = !s.panel_expanded),
            );
        }
        header = header
            .child(if matches!(work, Work::Details | Work::Connection) {
                self.tool("work", "Open work", &WORK)
                    .help("Work")
                    .on_press(|s: &mut State| s.open_work(Work::Tasks))
            } else {
                self.tool("details", "Open settings", &GEAR)
                    .help("Settings")
                    .on_press(|s: &mut State| s.open_work(Work::Details))
            })
            .child(
                self.tool("close-work", "Close panel", &CLOSE)
                    .on_press(State::close_work),
            );
        let mut panel = self
            .card(col())
            .key("work-panel")
            .role("complementary")
            .label(if matches!(work, Work::Details | Work::Connection) {
                "Settings"
            } else {
                "Work"
            })
            .on_escape(|s: &mut State, _| s.close_work())
            .size(inner, height - 2.0 * GAP)
            .child(header);
        if matches!(
            work,
            Work::Tasks | Work::Preview | Work::Files | Work::PullRequest
        ) {
            panel = panel.child(self.viewers(work));
        }
        panel = panel.child(match work {
            Work::Preview => self.preview(s, inner, height - VIEWER_BAR, reduced),
            Work::Connection => self.connection(s),
            Work::Details => self.details(s, inner, height),
            Work::PullRequest => self.pull_request(s, reduced),
            Work::Tasks => self.tasks(s, reduced),
            Work::Files => self.file_viewer(s),
            Work::Automations => self.automations(s, narrow),
            Work::NeedsYou => self.needs_you(s),
            Work::Task(id) => self.task_activity(s, id, inner - 40.0, reduced),
            Work::Activity(id) => self.process(s, id, reduced),
        });
        if narrow {
            panel = panel
                .pin(Some(GAP), Some(GAP), None, None)
                .role("dialog")
                .modal(false, State::close_work)
                .focus_return("composer");
            if !reduced {
                panel = panel
                    .transition(Transition::offset(width, 0.0))
                    .transition_motion(
                        Curve::tween(0.24, Easing::EASE_OUT),
                        Curve::tween(0.20, Easing::EASE_OUT),
                    );
            }
        }
        panel
    }

    pub(super) fn spinner(&self, key: &str, reduced: bool) -> El {
        use rune::{Beat, Sequence};
        const TURN: &[Beat] = &[
            Beat::new(0.0),
            Beat::new(1.1)
                .rotate(std::f32::consts::TAU)
                .easing(Easing::LINEAR),
        ];
        let ring = icon(&RING, 16.0)
            .key(format!("spin-{key}"))
            .color(self.accent);
        if reduced {
            ring
        } else {
            ring.sequence(Sequence::new(TURN).repeating())
        }
    }

    pub(super) fn status(&self, state: Status) -> El {
        let (image, tint) = match state {
            Status::AwaitingApproval { .. } => (&REVIEW, self.accent),
            Status::Completed | Status::Approved => (&DONE, self.green),
            Status::Failed => (&REVIEW, self.error),
            _ if running(state) => (&RING, self.accent),
            _ => (&STOPPED, self.muted),
        };
        icon(image, 16.0).color(tint).help(state.label())
    }

    pub(super) fn mark(&self, key: &str, state: Status, reduced: bool) -> El {
        match state {
            Status::Queued => icon(&PENDING, 16.0).color(self.muted),
            _ if running(state) => self.spinner(key, reduced),
            _ => self.status(state),
        }
    }

    fn task_status(&self, task: &Task, reduced: bool) -> El {
        let (glyph, tint) = match task.state {
            TaskState::Active | TaskState::Waiting => {
                return self.spinner(&format!("task-{}", task.id), reduced);
            }
            TaskState::Blocked => (&REVIEW, self.accent),
            TaskState::Completed => (&DONE, self.green),
            TaskState::Failed => (&REVIEW, self.error),
            TaskState::Cancelled => (&STOPPED, self.muted),
        };
        icon(glyph, 16.0).color(tint)
    }

    /// Icon, title, one quiet line and the time.
    pub(super) fn work_row(
        &self,
        key: &str,
        image: El,
        title: El,
        line: Option<&str>,
        time: Option<String>,
    ) -> El {
        let mut words = col().grow(1.0).shrink().min_w(0.0).gap(1.0).child(title);
        if let Some(line) = line {
            words = words.child(self.note(line).truncate().help_when_truncated(line));
        }
        let mut item = row()
            .key(key)
            .role("button")
            .label(line.unwrap_or("Open"))
            .focusable(true)
            .w_full()
            .items_start()
            .gap(11.0)
            .px(10.0)
            .py(7.0)
            .radius(9.0)
            .hover(self.track)
            .focus_ring(1.5, 1.0, self.accent)
            .child(row().h(19.0).center_y().child(image))
            .child(words);
        if let Some(time) = time {
            item = item.child(self.note(&time));
        }
        item
    }

    pub(super) fn row_title(&self, title: &str) -> El {
        self.label(title).truncate().help_when_truncated(title)
    }

    pub(super) fn section(&self, title: &str) -> El {
        self.note(title).px(10.0).pt(16.0).pb(5.0)
    }

    fn task_row(&self, task: &Task, reduced: bool) -> El {
        let id = task.id;
        let open = !task.state.terminal();
        let title = heading(task);
        let line = progress(task);
        let mut words = col()
            .w_full()
            .gap(1.0)
            .child(self.row_title(&title).font(STRONG))
            .child(self.note(&line).truncate().help_when_truncated(&line));
        if open && !task.steps.is_empty() {
            words = words.child(row().w_full().pt(6.0).child(self.bar(task)));
        }
        self.work_row(
            &format!("task-open-{id}"),
            self.task_status(task, reduced),
            words,
            None,
            elapsed(task.started_at).filter(|_| open),
        )
        .label(format!("{title}. {line}"))
        .on_press(move |s: &mut State| s.open_work(Work::Task(id)))
    }

    fn helper_row(&self, helper: &Helper, reduced: bool) -> El {
        let id = helper.run_id;
        self.work_row(
            &format!("helper-{id}"),
            self.mark(&format!("helper-{id}"), helper.status, reduced),
            self.row_title(&helper.goal),
            Some(&doing(helper)),
            elapsed(helper.started_at).filter(|_| running(helper.status)),
        )
        .on_press(move |s: &mut State| s.open_work(Work::Activity(id)))
    }

    /// The parts dux handed out and what it waits for, joined to their task by a line.
    /// The bar already shows the steps of a workflow.
    fn parts(&self, task: &Task, reduced: bool) -> Option<El> {
        let helpers = if task.steps.is_empty() {
            task.helpers.as_slice()
        } else {
            &[]
        };
        if helpers.is_empty() && task.waits.is_empty() {
            return None;
        }
        let mut rows = col().grow(1.0).shrink().min_w(0.0);
        for helper in helpers {
            rows = rows.child(self.helper_row(helper, reduced));
        }
        let parts = row()
            .key(format!("helpers-{}", task.id))
            .w_full()
            .pl(17.0)
            .gap(8.0)
            .child(el().w(1.0).h_full().fill(self.edge))
            .child(self.waits(task, rows));
        Some(parts)
    }

    fn waits(&self, task: &Task, mut rows: El) -> El {
        for (index, wait) in task.waits.iter().enumerate() {
            let id = task.id;
            rows = rows.child(
                self.work_row(
                    &format!("wait-{id}-{index}"),
                    icon(&PENDING, 16.0).color(self.muted),
                    self.row_title(&wait.title),
                    Some(&wait.detail),
                    None,
                )
                .on_press(move |s: &mut State| s.open_work(Work::Task(id))),
            );
        }
        rows
    }

    /// Continue or stop a task at the revision on screen.
    fn task_control(&self, s: &State, task: &Task, action: TaskAction) -> El {
        let (space, id, revision) = (s.page.space.id, task.id, task.revision);
        let (key, title) = match action {
            TaskAction::Resume => ("continue", "Continue"),
            TaskAction::Stop => ("stop-task", "Stop"),
        };
        self.button(&format!("{key}-{id}"), title)
            .px(12.0)
            .border(1.0, self.edge)
            .child(self.label(title))
            .disabled(s.pending)
            .on_press(move |s: &mut State| s.post(Command::Task(space, id, revision, action)))
    }

    /// Work that stopped and needs the user before it can go on.
    fn paused(&self, s: &State, task: &Task) -> El {
        let id = task.id;
        col()
            .key(format!("paused-{id}"))
            .w_full()
            .gap(4.0)
            .padding(13.0)
            .radius(10.0)
            .fill(self.accent.alpha(0.08))
            .border(1.0, self.edge)
            .child(self.row_title(&heading(task)).font(STRONG))
            .child(self.note(&progress(task)).wrap_anywhere())
            .child(
                row()
                    .w_full()
                    .gap(8.0)
                    .pt(7.0)
                    .child(self.task_control(s, task, TaskAction::Resume))
                    .child(self.task_control(s, task, TaskAction::Stop))
                    .child(spacer())
                    .child(
                        self.button(&format!("task-open-{id}"), "See what happened")
                            .px(8.0)
                            .child(self.note("Details"))
                            .on_press(move |s: &mut State| s.open_work(Work::Task(id))),
                    ),
            )
    }

    fn tasks(&self, s: &State, reduced: bool) -> El {
        let query = s.search.text.trim().to_lowercase();
        let found = |title: &str| title.to_lowercase().contains(&query);
        let mut waiting = Vec::new();
        let mut active = Vec::new();
        let mut done = Vec::new();
        for task in s.page.tasks.iter().filter(|t| found(&t.goal)) {
            match task.state {
                TaskState::Blocked => {
                    waiting.push(self.paused(s, task));
                    waiting.extend(self.parts(task, reduced));
                }
                TaskState::Active | TaskState::Waiting => {
                    active.push(self.task_row(task, reduced));
                    active.extend(self.parts(task, reduced));
                }
                _ => done.push(self.task_row(task, reduced)),
            }
        }
        for entry in s.page.entries.iter().rev() {
            let run = &entry.run;
            // A finished answer is already in the conversation.
            let settled =
                !running(run.status) && !matches!(run.status, Status::AwaitingApproval { .. });
            if task_for(s, entry).is_some() || !found(&run.task) || (s.personal && settled) {
                continue;
            }
            let id = run.id;
            let title = match run.task.split_once(';') {
                Some((goal, _)) if run.chat.is_none() && !goal.is_empty() => goal,
                _ => &run.task,
            };
            let item = self
                .work_row(
                    &format!("open-{id}"),
                    self.mark(&format!("run-{id}"), run.status, reduced),
                    self.row_title(title),
                    Some(run.status.label()),
                    None,
                )
                .on_press(move |s: &mut State| s.open_work(Work::Activity(id)));
            match run.status {
                Status::AwaitingApproval { .. } => waiting.push(item),
                status if running(status) => active.push(item),
                _ => done.push(item),
            }
        }
        let mut list = col()
            .key("work-list")
            .w_full()
            .grow(1.0)
            .shrink()
            .min_h(0.0)
            .scroll(ScrollSpec::default())
            .scroll_edge_fade(10.0)
            .px(10.0)
            .pb(16.0);
        if waiting.is_empty() && active.is_empty() && done.is_empty() {
            list = list.child(
                self.note(if query.is_empty() {
                    "When dux splits up work, you can follow it here."
                } else {
                    "No matching work"
                })
                .padding(10.0)
                .wrap_anywhere(),
            );
        }
        for (title, rows) in [("Needs you", waiting), ("In progress", active)] {
            if !rows.is_empty() {
                list = list.child(self.section(title));
                list = rows.into_iter().fold(list, El::child);
            }
        }
        if !done.is_empty() {
            let open = s.show_done || !s.personal || !query.is_empty();
            list = list.child(
                self.button("toggle-done", "Finished work")
                    .expanded(open)
                    .w_full()
                    .mt(12.0)
                    .px(10.0)
                    .gap(7.0)
                    .hover(self.track)
                    .child(self.note("Done"))
                    .child(self.note(&done.len().to_string()))
                    .child(spacer())
                    .child(self.chevron(open))
                    .on_press(|s: &mut State| s.show_done = !s.show_done),
            );
            if open {
                list = done.into_iter().fold(list, El::child);
            }
        }
        let mut view = col().key("tasks").w_full().grow(1.0).shrink().min_h(0.0);
        if s.progress == crate::guide::Progress::Started && !s.page.tasks.is_empty() {
            view = view.child(self.first_work());
        }
        if !s.personal || s.page.tasks.len() > 8 {
            view = view.child(
                row().w_full().px(18.0).child(
                    self.field()
                        .gap(8.0)
                        .child(icon(&SEARCH, 14.0).color(self.muted))
                        .child(
                            text_input(&s.search, LABEL)
                                .key("search-tasks")
                                .label("Search tasks")
                                .placeholder("Search", self.muted)
                                .caret(self.accent, self.accent.alpha(0.24))
                                .color(self.ink)
                                .single_line()
                                .h(20.0)
                                .grow(1.0)
                                .shrink()
                                .min_w(0.0)
                                .on_edit(|s: &mut State| &mut s.search),
                        ),
                ),
            );
        }
        view.child(list)
    }

    pub(super) fn chevron(&self, open: bool) -> El {
        icon(&CHEVRON, 14.0).color(self.muted).rotate(if open {
            0.0
        } else {
            -std::f32::consts::FRAC_PI_2
        })
    }

    fn sheet(&self, key: String) -> El {
        col()
            .key(key)
            .w_full()
            .grow(1.0)
            .shrink()
            .min_h(0.0)
            .scroll(ScrollSpec::default())
            .scroll_edge_fade(10.0)
            .px(20.0)
            .pb(20.0)
    }

    fn heading(&self, title: &str) -> El {
        text(title)
            .font(TextStyle::new(17.0, 600.0).lh(24.0))
            .color(self.ink)
            .max_lines(4)
            .wrap_anywhere()
            .selectable(true)
    }

    fn prose_line(&self, value: &str) -> El {
        text(value)
            .font(READ)
            .color(self.ink)
            .wrap_anywhere()
            .selectable(true)
    }

    fn task_activity(&self, s: &State, id: i64, width: f32, reduced: bool) -> El {
        let Some(task) = s.page.tasks.iter().find(|t| t.id == id) else {
            return self
                .note("This task is no longer in the current view.")
                .padding(20.0);
        };
        let mut status = row()
            .w_full()
            .center_y()
            .gap(8.0)
            .pt(6.0)
            .child(self.task_status(task, reduced))
            .child(self.note(&progress(task)).shrink().min_w(0.0).truncate())
            .child(spacer());
        if task.state == TaskState::Blocked {
            status = status.child(self.task_control(s, task, TaskAction::Resume));
        }
        if !task.state.terminal() {
            status = status.child(self.task_control(s, task, TaskAction::Stop));
        }
        let mut view = self
            .sheet(format!("task-activity-{id}"))
            .child(self.heading(&heading(task)))
            .child(status);
        if let Some(error) = &s.error {
            view = view.child(self.warning(error).mt(8.0));
        }
        if let Some(summary) = task.summary.as_ref().filter(|text| **text != task.goal) {
            view = view.child(self.prose_line(summary).pt(12.0));
        }
        // The coordinator plans without a trace. Its row appears once it does something itself.
        if let Some(lead) = task.lead.as_ref().filter(|lead| lead.operation.is_some()) {
            let id = lead.run_id;
            view = view.child(self.note("Coordinator").pt(20.0).pb(4.0)).child(
                self.work_row(
                    &format!("lead-{id}"),
                    self.mark(&format!("lead-{id}"), lead.status, reduced),
                    self.row_title(&lead_line(lead)),
                    None,
                    None,
                )
                .on_press(move |s: &mut State| s.open_work(Work::Activity(id))),
            );
        }
        if !task.steps.is_empty() {
            view = view
                .child(self.note("Steps").pt(20.0).pb(8.0))
                .child(self.steps(task, width, reduced));
        }
        if !task.waits.is_empty() {
            view = view
                .child(self.note("Waiting for").pt(20.0).pb(4.0))
                .child(self.waits(task, col().w_full()));
        }
        if !task.helpers.is_empty() && task.steps.is_empty() {
            view = view.child(self.note("Helpers").pt(20.0).pb(4.0));
            let mut rows = col().w_full();
            for helper in &task.helpers {
                rows = rows.child(self.helper_row(helper, reduced));
            }
            view = view.child(rows);
        }
        view = view.child(
            self.button("toggle-activity", "Technical log")
                .expanded(s.show_activity)
                .w_full()
                .mt(16.0)
                .hover(self.track)
                .child(self.note("Technical log"))
                .child(spacer())
                .child(self.chevron(s.show_activity))
                .on_press(|s: &mut State| s.show_activity = !s.show_activity),
        );
        if !s.show_activity {
            return view;
        }
        match &s.inspection {
            Some(Ok(Inspection::Task(detail))) if detail.id == id => self.task_log(view, detail),
            Some(Err(error)) => view.child(self.warning(&error.to_string())),
            _ => view.child(self.note("Loading activity…")),
        }
    }

    fn task_log(&self, mut view: El, task: &Task) -> El {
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
                    .py(5.0)
                    .child(self.label(&name).shrink().min_w(0.0).truncate())
                    .child(spacer())
                    .child(self.note(&event.source)),
            );
        }
        view
    }

    /// One run: what it was asked, what it did and what came out.
    fn process(&self, s: &State, id: RunId, reduced: bool) -> El {
        let entry = match &s.inspection {
            Some(Ok(Inspection::Run(entry))) if entry.run.id == id => Some(entry.as_ref()),
            _ => s.page.entries.iter().find(|e| e.run.id == id),
        };
        let Some(entry) = entry else {
            return match &s.inspection {
                Some(Err(error)) => self.warning(&error.to_string()).padding(20.0),
                _ => self.note("Loading…").padding(20.0),
            };
        };
        let run = &entry.run;
        let space = s.page.space.id;
        let helper = s
            .page
            .tasks
            .iter()
            .flat_map(|t| &t.helpers)
            .find(|h| h.run_id == id);
        let line = helper.map_or_else(|| run.status.label().to_owned(), doing);
        let mut status = row()
            .w_full()
            .center_y()
            .gap(8.0)
            .pt(6.0)
            .child(self.mark(&format!("process-{id}"), run.status, reduced))
            .child(self.note(&line).shrink().min_w(0.0).truncate())
            .child(spacer());
        let chat = run.chat.as_ref();
        if let (Some(chat), Some(_)) = (chat, helper) {
            let attempt = chat.attempt_id;
            let resume = run.status.can_resume();
            if resume || run.status.can_steer() {
                let title = if resume { "Continue" } else { "Stop" };
                status = status.child(
                    self.button(&format!("process-control-{attempt}-{resume}"), title)
                        .px(12.0)
                        .border(1.0, self.edge)
                        .child(self.label(title))
                        .disabled(s.pending)
                        .on_press(move |s: &mut State| {
                            let control = Control::new(attempt);
                            s.post(if resume {
                                Command::Resume(space, id, control)
                            } else {
                                Command::Cancel(space, id, control)
                            });
                        }),
                );
            }
        }
        let mut view = self
            .sheet(format!("events-{id}"))
            .child(self.heading(&run.task))
            .child(status);
        if let Some(error) = &s.error {
            view = view.child(self.warning(error).mt(8.0));
        }
        let asked = chat
            .and_then(|c| c.messages.first())
            .filter(|_| helper.is_some())
            .map(|m| m.text.trim())
            // The heading already shows the first line.
            .map(|text| text.strip_prefix(run.task.as_str()).unwrap_or(text).trim())
            .filter(|text| !text.is_empty());
        if let Some(asked) = asked {
            view = view
                .child(self.note("Task from dux").pt(20.0).pb(6.0))
                .child(self.prose_line(asked));
        }
        let latest = entry
            .activity
            .iter()
            // The operation starts after its approval, so it is still the latest work.
            .rfind(|a| a.kind != ActivityKind::Approved)
            .filter(|_| run.status == Status::Generating)
            .map(|a| a.id);
        let lines = entry
            .activity
            .iter()
            .filter_map(|event| {
                let words = match event.kind {
                    ActivityKind::Operation => describe(&event.text, latest == Some(event.id)),
                    ActivityKind::Steered => format!("You added: {}", event.text),
                    ActivityKind::Started
                    | ActivityKind::Generating
                    | ActivityKind::CodeStarted
                    | ActivityKind::CodeFinished
                    | ActivityKind::Superseded => return None,
                    ActivityKind::Completed if chat.is_some() => "Finished".into(),
                    _ => event.text.clone(),
                };
                Some((event, words))
            })
            .collect::<Vec<_>>();
        if !lines.is_empty() {
            view = view.child(self.note("Progress").pt(20.0).pb(6.0));
        }
        for (event, words) in lines {
            let time = event.at.get(11..16).unwrap_or(&event.at);
            view = view.child(
                row()
                    .key(format!("event-{}", event.id))
                    .w_full()
                    .items_start()
                    .gap(12.0)
                    .py(4.0)
                    .child(self.note(time).w(38.0))
                    .child(self.prose_line(&words).grow(1.0).shrink().min_w(0.0)),
            );
        }
        let result = chat
            .and_then(|c| c.messages.last())
            .filter(|m| m.role == Role::Assistant && !m.text.is_empty());
        if let (Some(result), Some(_)) = (result, helper) {
            view = view.child(self.note("Result").pt(20.0).pb(6.0));
            view = view.child(if run.workflow == workflow::SCRIPT {
                self.prose_line(&result.text)
            } else {
                Markdown::new(&result.text)
                    .key(format!("result-{id}"))
                    .selectable(true)
                    .scroll_wide(true)
                    .wrap_anywhere(true)
                    .on_link_tx(reply::open_link)
                    .render(&self.prose)
            });
        }
        view = self.files(s, view, entry);
        let can_hint = helper.is_some() && matches!(run.status, Status::Generating);
        let mut page = col().w_full().grow(1.0).shrink().min_h(0.0).child(view);
        if can_hint {
            page = page.child(
                row()
                    .w_full()
                    .center_y()
                    .gap(6.0)
                    .px(14.0)
                    .pb(14.0)
                    .pt(8.0)
                    .child(
                        self.field().child(
                            text_input(&s.hint, LABEL)
                                .key("hint")
                                .label("Add a hint for this helper")
                                .placeholder("Add a hint", self.muted)
                                .caret(self.accent, self.accent.alpha(0.24))
                                .color(self.ink)
                                .single_line()
                                .grow(1.0)
                                .shrink()
                                .min_w(0.0)
                                .on_edit(|s: &mut State| &mut s.hint)
                                .on_submit(move |s: &mut State, _: &mut Tx| s.send_hint(id)),
                        ),
                    )
                    .child(
                        self.tool("send-hint", "Send hint", &SEND)
                            .disabled(s.pending || s.hint.text.trim().is_empty())
                            .on_press(move |s: &mut State| s.send_hint(id)),
                    ),
            );
        }
        page
    }

    /// The files a run edited, folded away until someone wants them.
    fn files(&self, s: &State, mut view: El, entry: &Entry) -> El {
        let mut files = entry
            .activity
            .iter()
            .filter(|a| a.kind == ActivityKind::Operation)
            .filter_map(|a| a.text.split_once(" · "))
            .filter(|(name, _)| matches!(*name, "fs.edit" | "fs.write" | "fs.patch"))
            .map(|(_, path)| path)
            .collect::<Vec<_>>();
        files.sort_unstable();
        files.dedup();
        if files.is_empty() {
            return view;
        }
        view = view.child(
            self.button("toggle-files", "Edited files")
                .expanded(s.show_files)
                .w_full()
                .mt(16.0)
                .gap(7.0)
                .hover(self.track)
                .child(self.note("Edited files"))
                .child(self.note(&files.len().to_string()))
                .child(spacer())
                .child(self.chevron(s.show_files))
                .on_press(|s: &mut State| s.show_files = !s.show_files),
        );
        if s.show_files {
            for path in files {
                view = view.child(
                    text(path)
                        .font(SMALL.mono())
                        .color(self.muted)
                        .py(3.0)
                        .wrap_anywhere()
                        .selectable(true),
                );
            }
        }
        view
    }

    /// Up to two lines above the composer while the panel is closed: what needs the user, then
    /// what is going on.
    pub(super) fn strip(&self, s: &State, reduced: bool) -> Option<El> {
        let tasks = || s.page.tasks.iter();
        let paused = tasks().find(|t| t.state == TaskState::Blocked);
        let active = tasks().find(|t| matches!(t.state, TaskState::Active | TaskState::Waiting));
        let open = tasks().filter(|t| !t.state.terminal()).count();
        let shown = [paused, active].into_iter().flatten().collect::<Vec<_>>();
        if shown.is_empty() {
            return None;
        }
        let more = open.saturating_sub(shown.len());
        let last = shown.len() - 1;
        let mut strip = col()
            .key("work-strip")
            .w_full()
            .radius(11.0)
            .border(1.0, self.edge);
        for (index, task) in shown.into_iter().enumerate() {
            if index > 0 {
                strip = strip.child(el().w_full().h(1.0).fill(self.edge));
            }
            let id = task.id;
            let (title, line) = (heading(task), progress(task));
            let mut item = row()
                .key(format!("strip-{id}"))
                .role("button")
                .label(format!("{title}. {line}"))
                .focusable(true)
                .w_full()
                .h(40.0)
                .center_y()
                .gap(10.0)
                .px(14.0)
                .radius(11.0)
                .hover(self.track)
                .focus_ring(1.5, -1.0, self.accent)
                .child(self.task_status(task, reduced))
                .child(self.label(&title).shrink().min_w(0.0).truncate())
                .child(self.note(&line).grow(1.0).shrink().min_w(0.0).truncate())
                .on_press(move |s: &mut State| s.open_work(Work::Task(id)));
            if index == last && more > 0 {
                item = item.child(
                    self.button("strip-more", "Open work")
                        .px(8.0)
                        .child(self.label(&format!("{more} more")))
                        .on_press(|s: &mut State| s.open_work(Work::Tasks)),
                );
            } else if let Some(time) = elapsed(task.started_at) {
                item = item.child(self.note(&time));
            }
            strip = strip.child(item);
        }
        Some(strip)
    }
}
