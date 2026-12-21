//! Draws the steps of a workflow from top to bottom, with parallel steps side by side.

use super::work::{doing, title_of};
use super::*;
use dux_protocol::{Status, StepStatus, Task};

/// Two steps fit beside each other in the panel. More are listed below each other.
const COLUMNS: usize = 2;
const SPACE_BETWEEN: f32 = 12.0;

/// Groups steps so that each one comes after everything it needs.
pub(super) fn stages(steps: &[StepStatus]) -> Vec<Vec<&StepStatus>> {
    let mut stages: Vec<Vec<&StepStatus>> = Vec::new();
    let mut left = steps.iter().collect::<Vec<_>>();
    while !left.is_empty() {
        let (ready, rest): (Vec<_>, Vec<_>) = left.iter().partition(|step| {
            step.needs
                .iter()
                .all(|need| stages.iter().flatten().any(|done| done.id == *need))
        });
        if ready.is_empty() {
            // The server refuses cycles. Show unexpected steps instead of dropping them.
            stages.push(rest);
            break;
        }
        stages.push(ready);
        left = rest;
    }
    stages
}

fn list(names: &[String]) -> String {
    let names = names.iter().map(|n| title_of(n)).collect::<Vec<_>>();
    match names.as_slice() {
        [] => String::new(),
        [one] => one.clone(),
        [first @ .., last] => format!("{} and {last}", first.join(", ")),
    }
}

/// The step that explains what a running workflow is doing.
pub(super) fn current(task: &Task) -> Option<String> {
    let running = task
        .steps
        .iter()
        .filter(|step| step.state == "running")
        .map(|step| step.id.clone())
        .collect::<Vec<_>>();
    match running.len() {
        0 => None,
        1 => Some(format!("{} is running", list(&running))),
        _ => Some(format!("{} are running", list(&running))),
    }
}

impl Palette {
    /// One short bar per step.
    pub(super) fn bar(&self, task: &Task) -> El {
        let mut bar = row()
            .w_full()
            .h(3.0)
            .gap(3.0)
            .role("img")
            .label("Steps done so far");
        for step in &task.steps {
            bar = bar.child(el().h(3.0).grow(1.0).w(0.0).radius(1.5).fill(
                match step.state.as_str() {
                    "completed" => self.green,
                    "running" => self.accent,
                    "failed" => self.error,
                    _ => self.selected,
                },
            ));
        }
        bar
    }

    fn step(&self, task: &Task, step: &StepStatus, reduced: bool) -> El {
        let helper = task.helpers.iter().find(|h| Some(h.run_id) == step.run_id);
        let state = match step.state.as_str() {
            "completed" => Status::Completed,
            "failed" => Status::Failed,
            "running" => helper.map_or(Status::Generating, |h| h.status),
            "pending" => Status::Queued,
            _ => Status::Cancelled,
        };
        let line = match (step.state.as_str(), helper) {
            ("pending", _) if step.needs.is_empty() => "Waiting to start".into(),
            ("pending", _) => format!("Starts after {}", list(&step.needs)),
            ("skipped", _) => "Skipped".into(),
            (_, Some(helper)) => doing(helper),
            _ => "Stopped".into(),
        };
        let title = title_of(&step.id);
        let words = col()
            .grow(1.0)
            .shrink()
            .min_w(0.0)
            .gap(1.0)
            .child(self.label(&title).truncate().help_when_truncated(&title))
            .child(self.note(&line).max_lines(2).wrap_anywhere());
        let edge = if step.state == "running" {
            self.accent
        } else {
            self.edge
        };
        let node = row()
            .key(format!("step-{}", step.id))
            .label(format!("{title}. {line}"))
            .grow(1.0)
            .w(0.0)
            .items_start()
            .gap(10.0)
            .px(12.0)
            .py(9.0)
            .radius(10.0)
            .border(1.0, edge)
            .child(row().h(19.0).center_y().child(self.mark(
                &format!("step-{}", step.id),
                state,
                reduced,
            )))
            .child(words);
        match step.run_id {
            Some(id) => node
                .role("button")
                .focusable(true)
                .hover(self.track)
                .focus_ring(1.5, 1.0, self.accent)
                .on_press(move |s: &mut State| s.open_work(Work::Activity(id))),
            None => node.role("listitem"),
        }
    }

    /// Joins one stage to the next. `width` is the width of the steps.
    fn wire(&self, above: usize, below: usize, width: f32) -> El {
        let columns = |count: usize| if count == COLUMNS { COLUMNS } else { 1 };
        let ends = |count: usize| {
            let mut ends = row().w_full().h(9.0).gap(SPACE_BETWEEN);
            for _ in 0..columns(count) {
                ends = ends.child(
                    row()
                        .grow(1.0)
                        .w(0.0)
                        .h(9.0)
                        .center()
                        .child(el().w(1.0).h(9.0).fill(self.muted.alpha(0.5))),
                );
            }
            ends
        };
        let mut wire = col().w_full().items_center().child(ends(above));
        if columns(above) == COLUMNS || columns(below) == COLUMNS {
            wire = wire.child(
                el().w((width + SPACE_BETWEEN) / 2.0)
                    .h(1.0)
                    .fill(self.muted.alpha(0.5)),
            );
        }
        wire.child(ends(below))
    }

    pub(super) fn steps(&self, task: &Task, width: f32, reduced: bool) -> El {
        let mut view = col().key("steps").role("list").label("Steps").w_full();
        let mut above = None;
        for stage in stages(&task.steps) {
            if let Some(count) = above {
                view = view.child(self.wire(count, stage.len(), width));
            }
            above = Some(stage.len());
            if stage.len() > COLUMNS {
                let mut rows = col().w_full().gap(6.0);
                for step in stage {
                    rows = rows.child(row().w_full().child(self.step(task, step, reduced)));
                }
                view = view.child(rows);
            } else {
                let mut cells = row().w_full().gap(SPACE_BETWEEN);
                for step in stage {
                    cells = cells.child(self.step(task, step, reduced));
                }
                view = view.child(cells);
            }
        }
        view
    }
}
