use super::{Engine, Fault, Result, parse_uuid, receipts, spaces};
use dux_protocol::{AccountState, Approvals, PersonalSpace, Profile, Space};
use rusqlite::{Connection, OptionalExtension, params};
use uuid::Uuid;

pub(super) fn schema(db: &Connection) -> Result<()> {
    let legacy: bool = db.query_row(
        "SELECT [notnull] FROM pragma_table_info('spaces') WHERE name='directory'",
        [],
        |r| r.get(0),
    )?;
    if legacy {
        db.execute_batch("PRAGMA foreign_keys=OFF")?;
        let tx = db.unchecked_transaction()?;
        tx.execute_batch(
            "CREATE TABLE personal_spaces (
                id INTEGER PRIMARY KEY, directory TEXT, name TEXT NOT NULL,
                UNIQUE(directory,name)
             ) STRICT;
             INSERT INTO personal_spaces SELECT id,directory,name FROM spaces;
             DROP TABLE spaces;
             ALTER TABLE personal_spaces RENAME TO spaces;",
        )?;
        if tx.prepare("PRAGMA foreign_key_check")?.exists([])? {
            return Err(Fault::Storage(
                "Space migration would break a reference".into(),
            ));
        }
        tx.commit()?;
        db.execute_batch("PRAGMA foreign_keys=ON")?;
    }
    let tx = db.unchecked_transaction()?;
    tx.execute_batch(include_str!("turns.sql"))?;
    if !tx.prepare("SELECT 1 FROM profile")?.exists([])? {
        tx.execute("INSERT INTO spaces(name) VALUES('Main')", [])?;
        let main = tx.last_insert_rowid();
        let model =
            std::env::var("DUX_MODEL").unwrap_or_else(|_| crate::chatgpt::GPT_6_3_ASTRA.into());
        validate_model(&model)?;
        tx.execute(
            "INSERT INTO profile VALUES(1,?1,?2,?3,?4)",
            params![
                Uuid::new_v4().to_string(),
                Uuid::new_v4().to_string(),
                main,
                model
            ],
        )?;
    }
    tx.commit()?;
    Ok(())
}

pub(super) fn unused(db: &Connection, key: Uuid) -> Result<()> {
    if db.prepare("SELECT 1 FROM runs WHERE request_id=?1 UNION ALL SELECT 1 FROM chat_commands WHERE request_id=?1
        UNION ALL SELECT 1 FROM activity WHERE request_id=?1")?.exists([key.to_string()])? {
        return Err(Fault::Conflict("This request ID is already in use"));
    }
    Ok(())
}

pub(super) fn approvals(db: &Connection) -> Result<Approvals> {
    let mode: String = db.query_row("SELECT json_quote(approvals) FROM settings", [], |r| {
        r.get(0)
    })?;
    Ok(serde_json::from_str(&mode)?)
}

/// The model for work that nobody chose one for.
pub(super) fn model(db: &Connection) -> Result<String> {
    Ok(db.query_row("SELECT model FROM profile", [], |r| r.get(0))?)
}

fn validate_model(model: &str) -> Result<()> {
    if model.is_empty()
        || model.len() > 128
        || !model
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
    {
        return Err(Fault::Invalid("Invalid model name"));
    }
    Ok(())
}

/// The space a new project starts with.
const FIRST_SPACE: &str = "General";

fn create(db: &Connection, request: Uuid, name: String, folder: Option<&str>) -> Result<Space> {
    if name.is_empty()
        || name.trim() != name
        || name.len() > 64
        || name.chars().any(char::is_control)
    {
        return Err(Fault::Invalid("Choose a name of up to 64 bytes"));
    }
    unused(db, request)?;
    spaces::unique_name(db, &name, folder, None)?;
    if db.execute(
        "INSERT INTO spaces(name) SELECT ?1 WHERE
         (SELECT count(*) FROM spaces WHERE directory IS NULL) < ?2",
        params![name, spaces::MAX_SPACES],
    )? == 0
    {
        return Err(Fault::Conflict("You have reached the limit of 64 spaces"));
    }
    let space = Space {
        id: db.last_insert_rowid(),
        name,
    };
    if let Some(folder) = folder {
        db.execute(
            "INSERT INTO folders VALUES(?1,?2)",
            params![space.id, folder],
        )?;
    }
    Ok(space)
}

#[cfg(test)]
mod tests;

impl Engine {
    pub(crate) fn profile(&self, account: AccountState) -> Result<Profile> {
        let (server, generation, main_space_id, model): (String, String, _, _) =
            self.db.query_row(
                "SELECT server_id,generation,main,model FROM profile",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )?;
        Ok(Profile {
            server_id: parse_uuid(&server)?,
            generation: parse_uuid(&generation)?,
            main_space_id,
            model,
            approvals: approvals(&self.db)?,
            account,
            features: vec![
                "turns".into(),
                "personal_spaces".into(),
                "durable_approvals".into(),
                "folders".into(),
                "projects".into(),
                "robots".into(),
            ],
        })
    }

    pub(crate) fn set_approvals(&mut self, mode: Approvals) -> Result<()> {
        self.db.execute(
            "UPDATE settings SET approvals=json_extract(?1,'$')",
            [serde_json::to_string(&mode)?],
        )?;
        Ok(())
    }

    pub(crate) fn approvals_mode(&self) -> Result<Approvals> {
        approvals(&self.db)
    }

    pub(crate) fn select_model(&mut self, model: String) -> Result<()> {
        validate_model(&model)?;
        self.db.execute("UPDATE profile SET model=?1", [model])?;
        Ok(())
    }

    pub(crate) fn create_robot(&mut self, input: dux_protocol::CreateRobot) -> Result<Space> {
        if !input.valid() {
            return Err(Fault::Invalid(
                "Choose a robot and enter instructions of up to 2 KiB",
            ));
        }
        let intent = serde_json::to_string(&("robot", &input))?;
        let tx = self.db.transaction()?;
        if let Some(result) = receipts::prior(&tx, input.request_id, &intent)? {
            return Ok(result);
        }
        let space = create(&tx, input.request_id, input.name, None)?;
        tx.execute(
            "INSERT INTO robots(space,avatar,instructions) VALUES(?1,?2,?3)",
            params![space.id, input.avatar, input.instructions],
        )?;
        receipts::receipt(&tx, input.request_id, &intent, &space)?;
        tx.commit()?;
        Ok(space)
    }

    pub(crate) fn personal_space(&mut self, input: PersonalSpace) -> Result<Space> {
        let intent = serde_json::to_string(&("personal_space", &input.name))?;
        let tx = self.db.transaction()?;
        if let Some(result) = receipts::prior(&tx, input.request_id, &intent)? {
            return Ok(result);
        }
        let space = create(&tx, input.request_id, input.name, None)?;
        receipts::receipt(&tx, input.request_id, &intent, &space)?;
        tx.commit()?;
        Ok(space)
    }

    /// Opens a named space in a project, or the project's first one when no name is given.
    pub(crate) fn open_project(
        &mut self,
        request: Uuid,
        directory: String,
        name: Option<String>,
    ) -> Result<Space> {
        let intent = serde_json::to_string(&("open_project", &directory, &name))?;
        let tx = self.db.transaction()?;
        if let Some(result) = receipts::prior(&tx, request, &intent)? {
            return Ok(result);
        }
        let existing = if name.is_none() {
            tx.query_row(
                "SELECT s.id,s.name FROM folders f JOIN spaces s ON s.id=f.space
                 WHERE f.directory=?1 AND s.id!=(SELECT main FROM profile) ORDER BY s.id LIMIT 1",
                [&directory],
                |r| {
                    Ok(Space {
                        id: r.get(0)?,
                        name: r.get(1)?,
                    })
                },
            )
            .optional()?
        } else {
            None
        };
        let space = match existing {
            Some(space) => space,
            None => create(
                &tx,
                request,
                name.unwrap_or_else(|| FIRST_SPACE.into()),
                Some(&directory),
            )?,
        };
        receipts::receipt(&tx, request, &intent, &space)?;
        tx.commit()?;
        Ok(space)
    }
}
