use super::{Engine, Fault, Result, automations, code::Scope, events, tasks};
use rusqlite::{OptionalExtension, params};
use serde::Deserialize;
use serde_json::json;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Watch {
    connector: String,
    repository: String,
    revision: String,
    build: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Report {
    repository: String,
    revision: String,
    build: String,
    status: String,
}

pub(crate) struct Notification {
    pub connector: String,
    pub id: String,
    pub body: String,
    pub attempts: i64,
}

impl Engine {
    pub(crate) fn register_connector(&self, name: &str, space: i64, outgoing: bool) -> Result<()> {
        self.db
            .execute("INSERT INTO sources VALUES(?1,?2)", params![name, space])?;
        if outgoing {
            self.db.execute(
                "INSERT INTO destinations VALUES(?1,?2)",
                params![name, space],
            )?;
        }
        Ok(())
    }

    pub(crate) fn watch_check(&mut self, scope: Scope, input: Watch) -> Result<i64> {
        self.active(scope)?;
        for s in [&input.repository, &input.revision, &input.build] {
            super::validate_task(s)?
        }
        let tx = self.db.transaction()?;
        let task = tasks::owner(&tx, scope.run)?;
        if tx.execute("INSERT OR IGNORE INTO checks(connector,task,repository,revision,build)
            SELECT name,?2,?3,?4,?5 FROM sources WHERE name=?1 AND space=?6 AND (SELECT count(*) FROM checks WHERE task=?2)<16",
            params![input.connector,task,input.repository,input.revision,input.build,scope.space])?==0{return Err(Fault::Conflict("Unknown connector, duplicate check or limit reached"))}
        tx.execute("UPDATE tasks SET turns=max(turns,3) WHERE id=?1", [task])?;
        events::emit(
            &tx,
            task,
            "check.registered",
            "coordinator",
            Some(scope.run),
            json!({"connector":input.connector,"build":input.build}),
        )?;
        tx.commit()?;
        Ok(task)
    }

    pub(crate) fn report(
        &mut self,
        name: &str,
        space: i64,
        id: &str,
        report: Report,
    ) -> Result<()> {
        if !matches!(report.status.as_str(), "passed" | "failed") {
            return Err(Fault::Invalid("Invalid check status"));
        }
        let tx = self.db.transaction()?;
        if tx.execute(
            "INSERT OR IGNORE INTO received VALUES(?1,?2)",
            params![name, id],
        )? == 0
        {
            return Ok(());
        }
        let affected=tx.prepare("UPDATE checks SET result=?6 WHERE connector=?1 AND repository=?2 AND revision=?3 AND build=?4 AND result IS NULL
            AND task IN (SELECT id FROM tasks WHERE space=?5 AND state IN ('active','waiting','blocked')) RETURNING task")?
            .query_map(params![name,report.repository,report.revision,report.build,space,report.status],|r|r.get::<_,i64>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
        automations::check(
            &tx,
            space,
            &affected,
            &format!("{name}:{id}"),
            &report.status,
            json!({"connector":name,"repository":report.repository,"revision":report.revision,
                "build":report.build,"status":report.status}),
        )?;
        for task in affected {
            events::emit(
                &tx,
                task,
                "check.finished",
                "server",
                None,
                json!({"connector":name,"build":report.build,"status":report.status,"outcome":report.status,"delivery":id}),
            )?;
            events::evaluate(&tx, task)?;
        }
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn notification(&self) -> Result<Option<Notification>> {
        Ok(self.db.query_row("SELECT n.connector,e.id,e.kind,n.attempts,e.task,t.space FROM notifications n JOIN task_events e ON n.event=e.id JOIN tasks t ON e.task=t.id
            JOIN destinations d ON d.name=n.connector AND d.space=t.space WHERE n.due<=unixepoch() AND n.attempts<5 ORDER BY n.due,n.rowid LIMIT 1",[],|r|{
            let id:String=r.get(1)?;
            let body=json!({"id":id,"type":r.get::<_,String>(2)?,"task_id":r.get::<_,i64>(4)?,"space_id":r.get::<_,i64>(5)?}).to_string();
            Ok(Notification{connector:r.get(0)?,id,body,attempts:r.get(3)?})
        }).optional()?)
    }

    pub(crate) fn delivered(&mut self, notice: Notification, success: bool) -> Result<()> {
        let tx = self.db.transaction()?;
        let attempts = notice.attempts + 1;
        if success {
            tx.execute(
                "DELETE FROM notifications WHERE event=?1 AND connector=?2",
                params![notice.id, notice.connector],
            )?;
        } else {
            tx.execute("UPDATE notifications SET attempts=?3,due=unixepoch()+(1 << ?3) WHERE event=?1 AND connector=?2",params![notice.id,notice.connector,attempts])?;
        }
        if success || attempts >= 5 {
            let task = tx.query_row(
                "SELECT task FROM task_events WHERE id=?1",
                [notice.id.clone()],
                |r| r.get(0),
            )?;
            events::emit(
                &tx,
                task,
                if success {
                    "notification.delivered"
                } else {
                    "notification.failed"
                },
                "server",
                None,
                json!({"event":notice.id,"connector":notice.connector,"attempts":attempts}),
            )?;
        }
        tx.commit()?;
        Ok(())
    }
}
