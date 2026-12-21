//! Starts workflows from schedules and events, and describes what a Space repeats by itself.
//!
//! The cause of a launch is stored in the transaction that observed it, under a key that is unique
//! per source. A restart, a repeated webhook or a second tick therefore starts nothing twice.

use super::{Engine, Fault, Result, code::Scope, personal, workflows};
use dux_protocol::{
    Launch, NeedsYou, Notification, Notify, RunId, Schedule, Space, TaskEvent,
    automation::{Automations, Item, Outcome, Section, title},
};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use uuid::Uuid;

/// Caps the launches of one trigger that wait for their turn.
const MAX_QUEUED: i64 = 16;
/// Caps how often one trigger starts work, so a workflow that causes its own event stays bounded.
const MAX_HOURLY: i64 = 12;
const MAX_TRIGGERS: i64 = 32;

fn schedule_source(id: i64) -> String {
    format!("schedule:{id}")
}

fn trigger_source(id: &str) -> String {
    format!("trigger:{id}")
}

/// Queues the occurrence of a scheduled workflow.
pub(super) fn occurrence(
    db: &Connection,
    space: i64,
    id: i64,
    at: i64,
    spec: &Schedule,
) -> Result<()> {
    let workflow = spec.workflow.as_ref().ok_or(Fault::Missing)?;
    db.execute(
        "INSERT OR IGNORE INTO launches(source,cause,space,workflow,input,notify) VALUES(?1,?2,?3,?4,?5,?6)",
        params![
            schedule_source(id),
            at.to_string(),
            space,
            workflow,
            spec.input.to_string(),
            serde_json::to_string(&notification(spec.notify)?)?
        ],
    )?;
    Ok(())
}

pub(super) fn notification(notify: Notify) -> Result<Notification> {
    Ok(match notify {
        Notify::Never => Notification::Never,
        Notify::OnFailure => Notification::OnFailure,
        Notify::Always => Notification::Always,
        Notify::OnChange => {
            return Err(Fault::Invalid(
                "A workflow reports always, on_failure or never",
            ));
        }
    })
}

pub(super) fn unschedule(db: &Connection, id: i64) -> Result<()> {
    forget(db, &schedule_source(id))
}

fn forget(db: &Connection, source: &str) -> Result<()> {
    db.execute(
        "DELETE FROM launches WHERE source=?1 AND task IS NULL",
        [source],
    )?;
    Ok(())
}

struct Cause<'a> {
    space: i64,
    /// Tasks whose own subscriptions match. Subscriptions of the Space always do.
    tasks: &'a [i64],
    kind: &'a str,
    outcome: Option<&'a str>,
    key: &'a str,
    event: Value,
}

fn queue(db: &Connection, cause: &Cause<'_>) -> Result<()> {
    let matching = db
        .prepare(
            "SELECT id,workflow FROM triggers WHERE space=?1 AND event=?2
             AND (outcome IS NULL OR outcome=?3)
             AND (task IS NULL OR task IN (SELECT value FROM json_each(?4)))",
        )?
        .query_map(
            params![
                cause.space,
                cause.kind,
                cause.outcome,
                serde_json::to_string(cause.tasks)?
            ],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
        )?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for (id, workflow) in matching {
        db.execute(
            "INSERT OR IGNORE INTO launches(source,cause,space,workflow,input,notify)
             SELECT ?1,?2,?3,?4,?5,?6 WHERE
             (SELECT count(*) FROM launches WHERE source=?1 AND task IS NULL AND failure IS NULL)<?7",
            params![
                trigger_source(&id),
                cause.key,
                cause.space,
                workflow,
                json!({"event":cause.event}).to_string(),
                serde_json::to_string(&Notification::Always)?,
                MAX_QUEUED
            ],
        )?;
    }
    Ok(())
}

/// Queues the workflows that a task event starts. Work started by a trigger starts no other one,
/// so a failing workflow cannot restart itself.
pub(super) fn observe(db: &Connection, event: &TaskEvent) -> Result<()> {
    // A finished check is queued once per webhook, however many tasks watch it.
    if event.kind == "check.finished"
        || db
            .prepare("SELECT 1 FROM launches WHERE task=?1 AND source LIKE 'trigger:%'")?
            .exists([event.task_id])?
    {
        return Ok(());
    }
    queue(
        db,
        &Cause {
            space: event.space_id,
            tasks: &[event.task_id],
            kind: &event.kind,
            outcome: event.data.get("outcome").and_then(Value::as_str),
            key: &event.id.to_string(),
            event: json!(event),
        },
    )
}

/// Queues the workflows that a check result starts, whether or not a task waits for it.
pub(super) fn check(
    db: &Connection,
    space: i64,
    watching: &[i64],
    delivery: &str,
    outcome: &str,
    data: Value,
) -> Result<()> {
    queue(
        db,
        &Cause {
            space,
            tasks: watching,
            kind: "check.finished",
            outcome: Some(outcome),
            key: delivery,
            event: json!({"type":"check.finished","data":data}),
        },
    )
}

pub(super) struct Trigger {
    pub event: String,
    pub outcome: Option<String>,
    pub workflow: String,
    pub task: Option<i64>,
}

/// Reports whether an event with this name can have this outcome.
fn has_outcome(event: &str, outcome: &str) -> bool {
    match event {
        "check.finished" => matches!(outcome, "passed" | "failed"),
        "agent.settled" => matches!(outcome, "completed" | "failed" | "cancelled"),
        _ => false,
    }
}

impl Engine {
    pub(super) fn add_trigger(&mut self, scope: Scope, input: Trigger) -> Result<Uuid> {
        self.workflow(scope.space, &input.workflow)?;
        if input
            .outcome
            .as_ref()
            .is_some_and(|outcome| !has_outcome(&input.event, outcome))
        {
            return Err(Fault::Invalid(
                "Use outcome with check.finished (passed, failed) or agent.settled (completed, failed, cancelled)",
            ));
        }
        let id = Uuid::new_v4();
        if self.db.execute(
            "INSERT INTO triggers SELECT ?1,?2,?3,?4,?5,?6 WHERE
             (SELECT count(*) FROM triggers WHERE space=?2)<?7",
            params![
                id.to_string(),
                scope.space,
                input.task,
                input.event,
                input.outcome,
                input.workflow,
                MAX_TRIGGERS
            ],
        )? == 0
        {
            return Err(Fault::Busy);
        }
        Ok(id)
    }

    /// Removes a trigger of the Space, or of the task this run coordinates.
    pub(super) fn remove_trigger(&mut self, scope: Scope, id: Uuid) -> Result<bool> {
        let tx = self.db.transaction()?;
        let key = id.to_string();
        let removed = tx.execute(
            "DELETE FROM triggers WHERE space=?1 AND id=?2 AND
             (task IS NULL OR task IN (SELECT id FROM tasks WHERE owner=?3))",
            params![scope.space, key, scope.run.0],
        )? == 1;
        if removed {
            forget(&tx, &trigger_source(&key))?;
        }
        tx.commit()?;
        Ok(removed)
    }

    /// Turns the oldest queued launch into a task. Launches of one source run one after another.
    pub(super) fn launch_queued(&mut self) -> Result<bool> {
        let next: Option<(i64, i64, String, String, String)> = self
            .db
            .query_row(
                "SELECT id,space,workflow,input,notify FROM launches q
                 WHERE task IS NULL AND failure IS NULL
                 AND NOT EXISTS(SELECT 1 FROM launches l JOIN tasks t ON t.id=l.task
                    WHERE l.source=q.source AND t.state IN ('active','waiting'))
                 AND (source NOT LIKE 'trigger:%' OR (SELECT count(*) FROM launches l
                    WHERE l.source=q.source AND l.started>unixepoch()-3600)<?1)
                 ORDER BY id LIMIT 1",
                [MAX_HOURLY],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .optional()?;
        let Some((id, space, reference, input, notify)) = next else {
            return Ok(false);
        };
        let model = personal::model(&self.db)?;
        let input = Launch {
            request_id: Uuid::new_v4(),
            input: serde_json::from_str(&input)?,
            model: Some(model),
            notify: serde_json::from_str(&notify)?,
        };
        let definition = self.workflow(space, &reference)?;
        let tx = self.db.transaction()?;
        match workflows::automatic(&tx, space, &reference, definition, &input) {
            Ok(task) => {
                tx.execute(
                    "UPDATE launches SET task=?2,started=unixepoch() WHERE id=?1",
                    params![id, task],
                )?;
                tx.commit()?;
            }
            // Keep the reason, or this launch would block the ones behind it.
            Err(Fault::Invalid(reason) | Fault::Conflict(reason)) => {
                tx.rollback()?;
                self.refuse(id, reason)?;
            }
            Err(Fault::Busy) => {
                tx.rollback()?;
                self.refuse(id, "too much unfinished work in this Space")?;
            }
            Err(error) => return Err(error),
        }
        Ok(true)
    }

    fn refuse(&self, launch: i64, reason: &str) -> Result<()> {
        self.db.execute(
            "UPDATE launches SET failure=?2 WHERE id=?1",
            params![launch, reason],
        )?;
        Ok(())
    }

    /// Everything this Space repeats. Add a feature here and every interface shows it.
    pub(crate) fn automations(&self, space: i64) -> Result<Automations> {
        super::spaces::project(&self.db, space)?;
        let sections = [
            ("workflows", "Workflows", workflow_items(&self.db, space)?),
            ("schedules", "On a schedule", self.schedule_items(space)?),
            (
                "triggers",
                "When something happens",
                trigger_items(&self.db, space)?,
            ),
        ];
        Ok(Automations {
            sections: sections
                .into_iter()
                .filter(|(.., items)| !items.is_empty())
                .map(|(key, title, items)| Section {
                    key: key.into(),
                    title: title.into(),
                    items,
                })
                .collect(),
        })
    }

    fn schedule_items(&self, space: i64) -> Result<Vec<Item>> {
        self.schedules(space)?
            .into_iter()
            .map(|item| {
                let spec = &item.schedule;
                let mut detail = when(&spec.cron);
                if spec.timezone != "UTC" || detail.contains(" at ") {
                    detail.push_str(&format!(" ({})", spec.timezone));
                }
                let mut entry = Item {
                    key: format!("schedule-{}", item.id),
                    title: title(
                        spec.workflow
                            .as_deref()
                            .or(spec.script.as_deref())
                            .unwrap_or_default(),
                    ),
                    detail,
                    ..Item::default()
                };
                if spec.workflow.is_some() {
                    latest(&self.db, &schedule_source(item.id), &mut entry)?;
                } else {
                    let run: Option<(String, i64)> = self
                        .db
                        .query_row(
                            "SELECT r.state,(SELECT unixepoch(at) FROM activity WHERE run_id=r.id ORDER BY id LIMIT 1)
                             FROM code_runs c JOIN runs r ON r.id=c.run_id WHERE c.schedule_id=?1
                             ORDER BY r.id DESC LIMIT 1",
                            [item.id],
                            |r| Ok((r.get(0)?, r.get(1)?)),
                        )
                        .optional()?;
                    if let Some((state, at)) = run {
                        entry.last = Some(outcome(&state));
                        entry.at = Some(at);
                    }
                }
                Ok(entry)
            })
            .collect()
    }
}

fn outcome(state: &str) -> Outcome {
    match state {
        "completed" => Outcome::Passed,
        "failed" => Outcome::Failed,
        "active" | "waiting" | "generating" | "awaiting_approval" | "queued" => Outcome::Running,
        _ => Outcome::Stopped,
    }
}

fn latest(db: &Connection, source: &str, item: &mut Item) -> Result<()> {
    let row = db
        .query_row(
            "SELECT l.task,t.state,l.failure,coalesce(l.started,l.at) FROM launches l
             LEFT JOIN tasks t ON t.id=l.task WHERE l.source=?1 ORDER BY l.id DESC LIMIT 1",
            [source],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get::<_, Option<String>>(1)?,
                    r.get::<_, Option<String>>(2)?,
                    r.get(3)?,
                ))
            },
        )
        .optional()?;
    let Some((task, state, failure, at)) = row else {
        return Ok(());
    };
    item.task = task;
    item.at = Some(at);
    if let Some(reason) = failure {
        item.last = Some(Outcome::Failed);
        item.detail
            .push_str(&format!(". Could not start: {reason}"));
    } else {
        item.last = Some(state.as_deref().map_or(Outcome::Running, outcome));
    }
    Ok(())
}

fn workflow_items(db: &Connection, space: i64) -> Result<Vec<Item>> {
    Ok(db
        .prepare(
            "SELECT d.name,json_array_length(d.definition,'$.steps'),t.id,t.state,
                (SELECT unixepoch(a.at) FROM activity a JOIN parts p ON p.run=a.run_id
                 WHERE p.id=t.origin ORDER BY a.id LIMIT 1)
             FROM definitions d LEFT JOIN tasks t ON t.id=(SELECT max(id) FROM tasks
                WHERE space=d.space AND substr(workflow,1,length(d.name)+1)=d.name||'@')
             WHERE d.space=?1 AND d.version=(SELECT max(version) FROM definitions
                WHERE space=d.space AND name=d.name)
             ORDER BY d.rowid DESC LIMIT 64",
        )?
        .query_map([space], |r| {
            let name: String = r.get(0)?;
            let steps: i64 = r.get(1)?;
            Ok(Item {
                key: format!("workflow-{name}"),
                title: title(&name),
                detail: if steps == 1 {
                    "1 step".into()
                } else {
                    format!("{steps} steps")
                },
                task: r.get(2)?,
                last: r.get::<_, Option<String>>(3)?.as_deref().map(outcome),
                at: r.get(4)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?)
}

fn trigger_items(db: &Connection, space: i64) -> Result<Vec<Item>> {
    let triggers = db
        .prepare(
            "SELECT id,event,outcome,workflow FROM triggers WHERE space=?1
             UNION ALL SELECT id,event,NULL,script FROM hooks WHERE space=?1",
        )?
        .query_map([space], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<String>>(2)?,
                r.get::<_, String>(3)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    triggers
        .into_iter()
        .map(|(id, event, outcome, target)| {
            let mut item = Item {
                key: format!("trigger-{id}"),
                title: cause(&event, outcome.as_deref()).into(),
                detail: format!("Starts {}", title(&target)),
                ..Item::default()
            };
            latest(db, &trigger_source(&id), &mut item)?;
            Ok(item)
        })
        .collect()
}

fn cause(event: &str, outcome: Option<&str>) -> &'static str {
    match (event, outcome) {
        ("check.finished", Some("failed")) => "CI fails",
        ("check.finished", Some(_)) => "CI passes",
        ("check.finished", None) => "CI finishes",
        ("task.completed", _) => "A task is done",
        ("task.failed", _) => "A task fails",
        ("task.blocked", _) => "A task needs you",
        ("task.cancelled", _) => "A task is stopped",
        ("agent.settled", Some("failed")) => "A helper fails",
        ("agent.settled", _) => "A helper finishes",
        ("agent.asked", _) => "A helper asks a question",
        ("agent.answered", _) => "A helper gets an answer",
        ("run.steered", _) => "You redirect a helper",
        _ => "Something changes",
    }
}

/// Says a cron expression in words, or returns it when no short sentence fits.
fn when(cron: &str) -> String {
    let fields = cron.split_whitespace().collect::<Vec<_>>();
    let [minute, hour, day, month, weekday] = fields.as_slice() else {
        return cron.into();
    };
    let number = |text: &str| text.parse::<u8>().ok();
    if (*day, *month) != ("*", "*") {
        return cron.into();
    }
    if let (Some(every), "*", "*") = (minute.strip_prefix("*/"), *hour, *weekday) {
        return format!("Every {every} minutes");
    }
    let Some(at) = number(minute) else {
        return cron.into();
    };
    if (*hour, *weekday) == ("*", "*") {
        return "Every hour".into();
    }
    let Some(hour) = number(hour) else {
        return cron.into();
    };
    let days = match weekday.to_ascii_lowercase().as_str() {
        "*" => "Every day",
        "1-5" | "mon-fri" => "Weekdays",
        "0" | "7" | "sun" => "Sundays",
        "1" | "mon" => "Mondays",
        "2" | "tue" => "Tuesdays",
        "3" | "wed" => "Wednesdays",
        "4" | "thu" => "Thursdays",
        "5" | "fri" => "Fridays",
        "6" | "sat" => "Saturdays",
        _ => return cron.into(),
    };
    format!("{days} at {hour:02}:{at:02}")
}

/// Work that stopped for the user in any Space reachable from this one, grouped by Space.
pub(super) fn needs_you(db: &Connection, space: i64) -> Result<Vec<NeedsYou>> {
    Ok(db
        .prepare(
            "SELECT s.id,s.name,t.goal,coalesce(t.summary,'Paused'),t.id AS task,NULL FROM tasks t
                JOIN spaces s ON s.id=t.space WHERE t.state='blocked'
                AND s.directory IS (SELECT directory FROM spaces WHERE id=?1)
             UNION ALL
             SELECT s.id,s.name,r.task,'Waiting for your decision',NULL,r.id
                FROM runs r INDEXED BY approvals CROSS JOIN space_runs o ON o.run_id=r.id
                JOIN spaces s ON s.id=o.space_id WHERE r.state='awaiting_approval'
                AND s.directory IS (SELECT directory FROM spaces WHERE id=?1)
             ORDER BY 1 LIMIT 32",
        )?
        .query_map([space], |r| {
            Ok(NeedsYou {
                space: Space {
                    id: r.get(0)?,
                    name: r.get(1)?,
                },
                title: r.get(2)?,
                detail: r.get(3)?,
                task: r.get(4)?,
                run: r.get::<_, Option<i64>>(5)?.map(RunId),
            })
        })?
        .collect::<rusqlite::Result<_>>()?)
}

#[cfg(test)]
mod tests;
