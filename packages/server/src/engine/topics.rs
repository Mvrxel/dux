use super::{Engine, Fault, Result, parse_uuid, spaces, tasks};
use dux_protocol::{ChatPart, Message, Prompt, Quote, Run, RunId, SearchHit, Topic};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use uuid::Uuid;

pub(super) fn schema(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE VIRTUAL TABLE IF NOT EXISTS evidence USING fts5(text, space);
    CREATE TRIGGER IF NOT EXISTS index_parts AFTER INSERT ON parts BEGIN
      INSERT INTO evidence(rowid,text,space) VALUES(new.rowid,new.message->>'text',new.space);
    END;
    CREATE TABLE IF NOT EXISTS migrations(name TEXT PRIMARY KEY) STRICT;",
    )?;
    let tx = db.unchecked_transaction()?;
    if tx.execute(
        "INSERT OR IGNORE INTO migrations VALUES('public_messages')",
        [],
    )? == 1
    {
        tx.execute_batch("INSERT OR IGNORE INTO parts(id,space,run,group_id,message)
      SELECT m.value->>'id',s.space_id,r.id,m.value->>'id',m.value
      FROM runs r JOIN space_runs s ON r.id=s.run_id JOIN json_each(r.snapshot,'$.chat.messages') m
      WHERE r.workflow='chat' AND NOT EXISTS(SELECT 1 FROM anchors a WHERE a.run=r.id)
        AND (m.value->>'role'='user' OR (r.state='completed' AND m.value->>'text'!='')) ORDER BY r.id,m.key;")?;
    }
    tx.commit()?;
    Ok(())
}

pub(super) fn sequence(db: &Connection, space: i64) -> Result<i64> {
    Ok(db.query_row(
        "SELECT COALESCE(MAX(rowid),0) FROM parts WHERE space=?1",
        [space],
        |r| r.get(0),
    )?)
}

/// Stores a message that anchors automatic work without showing it in the conversation.
pub(super) fn quiet(db: &Connection, space: i64, message: &Message) -> Result<()> {
    store(db, space, message, message.id, true)
}

pub(super) fn part(db: &Connection, space: i64, message: &Message, group: Uuid) -> Result<()> {
    store(db, space, message, group, false)
}

fn store(db: &Connection, space: i64, message: &Message, group: Uuid, quiet: bool) -> Result<()> {
    let inserted = db.execute(
        "INSERT OR IGNORE INTO parts(id,space,run,group_id,message) VALUES(?1,?2,?3,?4,?5)",
        params![
            message.id.to_string(),
            space,
            message.run_id.0,
            group.to_string(),
            serde_json::to_string(message)?
        ],
    )?;
    if inserted != 0 && quiet {
        db.execute("INSERT INTO quiet VALUES(?1)", [message.id.to_string()])?;
    } else if inserted != 0 {
        super::live::part(db, space, message, group, db.last_insert_rowid())?;
    }
    if let Some(target) = message.reply_to {
        db.execute("INSERT OR IGNORE INTO links(topic,part,task) SELECT topic,?1,task FROM links WHERE part=?2",
            params![message.id.to_string(),target.to_string()])?;
    }
    Ok(())
}

/// The run whose message this one answers.
pub(super) fn answers(db: &Connection, message: &Message) -> Result<Option<RunId>> {
    let Some(target) = message.reply_to else {
        return Ok(None);
    };
    Ok(db
        .query_row(
            "SELECT run FROM parts WHERE id=?1",
            [target.to_string()],
            |r| Ok(RunId(r.get(0)?)),
        )
        .optional()?)
}

pub(super) fn validate(db: &Connection, space: i64, prompt: &Prompt) -> Result<()> {
    let seq = sequence(db, space)?;
    let seen = prompt.attention.as_ref().map_or(seq, |a| a.seen_through);
    if !(0..=seq).contains(&seen) {
        return Err(Fault::Invalid("Invalid attention sequence"));
    }
    for (id, through) in [
        (prompt.reply_to, seq),
        (prompt.attention.as_ref().and_then(|a| a.message_id), seen),
    ] {
        if let Some(id) = id {
            db.query_row(
                "SELECT 1 FROM parts WHERE space=?1 AND id=?2 AND rowid<=?3",
                params![space, id.to_string(), through],
                |_| Ok(()),
            )
            .optional()?
            .ok_or(Fault::Missing)?;
        }
    }
    Ok(())
}

/// Links the messages of a run to the topics of a task it changed.
pub(super) fn link(db: &Connection, task: i64, run: dux_protocol::RunId) -> Result<()> {
    db.execute(
        "INSERT OR IGNORE INTO links SELECT DISTINCT topic,p.id,?1 FROM
                 links l JOIN parts p ON p.run=?2 WHERE l.task=?1",
        params![task, run.0],
    )?;
    Ok(())
}

fn uuids(s: String) -> Result<Vec<Uuid>> {
    Ok(serde_json::from_str(&s)?)
}
/// The start of an answered message. Work that started by itself shows the name of its routine.
fn quote(data: Option<String>, quiet: bool) -> Result<Option<Quote>> {
    let mut quote: Option<Quote> = data.map(|text| serde_json::from_str(&text)).transpose()?;
    if let Some(quote) = quote.as_mut().filter(|_| quiet) {
        let name = quote.text.strip_prefix("Run ").unwrap_or(&quote.text);
        quote.text = dux_protocol::automation::title(name);
    }
    Ok(quote)
}

pub(super) fn recent(db: &Connection, space: i64, after: i64) -> Result<Vec<ChatPart>> {
    let mut stmt = db.prepare(
        "SELECT message,group_id,
        (SELECT json_group_array(DISTINCT task) FROM links WHERE part=p.id AND task IS NOT NULL),
        (SELECT json_group_array(topic) FROM links WHERE part=p.id),
        (SELECT json_object('role',o.message->>'role','text',substr(o.message->>'text',1,240))
            FROM parts o WHERE o.id=p.message->>'reply_to'),
        EXISTS(SELECT 1 FROM quiet WHERE part=p.message->>'reply_to')
        FROM parts p WHERE space=?1 AND rowid>?2 AND id NOT IN (SELECT part FROM quiet)
        ORDER BY rowid DESC LIMIT 32",
    )?;
    let mut rows = stmt.query(params![space, after])?;
    let mut out = Vec::new();
    let mut bytes = 0;
    while let Some(r) = rows.next()? {
        let data: String = r.get(0)?;
        bytes += data.len();
        if bytes > 128 * 1024 {
            break;
        }
        out.push(ChatPart {
            message: serde_json::from_str(&data)?,
            group_id: parse_uuid(&r.get::<_, String>(1)?)?,
            task_ids: serde_json::from_str(&r.get::<_, String>(2)?)?,
            topic_ids: serde_json::from_str(&r.get::<_, String>(3)?)?,
            quote: quote(r.get(4)?, r.get(5)?)?,
        });
    }
    out.reverse();
    Ok(out)
}

fn candidates(db: &Connection, space: i64, id: Option<i64>) -> Result<Vec<Topic>> {
    let mut stmt = db.prepare(
        "SELECT id,title,brief,(SELECT json_group_array(part) FROM
        (SELECT part FROM links WHERE topic=t.id ORDER BY rowid DESC LIMIT 12))
        FROM topics t WHERE space=?1 AND (?2 IS NULL OR id=?2) ORDER BY id DESC LIMIT 32",
    )?;
    let mut rows = stmt.query(params![space, id])?;
    let mut out = Vec::new();
    while let Some(r) = rows.next()? {
        out.push(Topic {
            id: r.get(0)?,
            title: r.get(1)?,
            brief: r.get(2)?,
            sources: uuids(r.get(3)?)?,
        });
    }
    Ok(out)
}

fn search(
    db: &Connection,
    space: i64,
    query: &str,
    topic: Option<i64>,
    limit: i64,
) -> Result<Vec<SearchHit>> {
    if query.len() > 512 || !(1..=16).contains(&limit) {
        return Err(Fault::Invalid("Search up to 512 bytes and 16 results"));
    }
    let terms = query
        .split(|c: char| !c.is_alphanumeric())
        .filter(|s| s.chars().count() > 1)
        .take(10)
        .map(|s| format!("\"{s}\""))
        .collect::<Vec<_>>()
        .join(" OR ");
    if terms.is_empty() {
        return Ok(vec![]);
    }
    let mut stmt = db.prepare(
        "SELECT p.id,snippet(evidence,0,'','','…',48),
        (SELECT json_group_array(topic) FROM links WHERE part=p.id)
        FROM evidence JOIN parts p ON p.rowid=evidence.rowid
        WHERE evidence MATCH ?1 AND p.space=?2 AND p.id NOT IN (SELECT part FROM quiet) AND (?3 IS NULL OR EXISTS(
           SELECT 1 FROM links WHERE part=p.id AND topic=?3))
        ORDER BY rank LIMIT ?4",
    )?;
    let mut rows = stmt.query(params![
        format!("space:{space} AND text:({terms})"),
        space,
        topic,
        limit
    ])?;
    let mut out = Vec::new();
    while let Some(r) = rows.next()? {
        out.push(SearchHit {
            message_id: parse_uuid(&r.get::<_, String>(0)?)?,
            excerpt: r.get::<_, String>(1)?.chars().take(512).collect(),
            topics: serde_json::from_str(&r.get::<_, String>(2)?)?,
        });
    }
    Ok(out)
}

impl Engine {
    pub(crate) fn read_message(&self, space: i64, id: Uuid, offset: usize) -> Result<Value> {
        let text: String = self
            .db
            .query_row(
                "SELECT message->>'text' FROM parts WHERE space=?1 AND id=?2",
                params![space, id.to_string()],
                |r| r.get(0),
            )
            .optional()?
            .ok_or(Fault::Missing)?;
        let tail = text
            .get(offset..)
            .ok_or(Fault::Invalid("Invalid byte offset"))?;
        let (chunk, rest) = tail.split_at(tail.floor_char_boundary(4096));
        if rest.is_empty() {
            Ok(json!({"messageId":id,"text":chunk}))
        } else {
            Ok(json!({"messageId":id,"text":chunk,"nextOffsetBytes":text.len()-rest.len()}))
        }
    }

    pub(crate) fn topics(&self, space: i64) -> Result<Vec<Topic>> {
        spaces::project(&self.db, space)?;
        candidates(&self.db, space, None)
    }
    pub(crate) fn topic(&self, space: i64, id: i64) -> Result<Topic> {
        candidates(&self.db, space, Some(id))?
            .pop()
            .ok_or(Fault::Missing)
    }
    pub(crate) fn search(
        &self,
        space: i64,
        text: &str,
        topic: Option<i64>,
        limit: i64,
    ) -> Result<Vec<SearchHit>> {
        spaces::project(&self.db, space)?;
        search(&self.db, space, text, topic, limit)
    }
    pub(crate) fn remember(
        &mut self,
        scope: super::code::Scope,
        id: Option<i64>,
        title: String,
        brief: String,
        sources: Vec<Uuid>,
    ) -> Result<Topic> {
        self.active(scope)?;
        super::validate_task(&title)?;
        super::validate_task(&brief)?;
        if sources.is_empty() || sources.len() > 8 {
            return Err(Fault::Invalid("Supply one to eight public source IDs"));
        }
        let tx = self.db.transaction()?;
        let topic = if let Some(id) = id {
            if tx.execute(
                "UPDATE topics SET brief=?1,title=?2 WHERE id=?3 AND space=?4",
                params![brief, title, id, scope.space],
            )? == 0
            {
                return Err(Fault::Missing);
            }
            id
        } else {
            tx.execute(
                "INSERT INTO topics(space,title,brief) VALUES(?1,?2,?3)",
                params![scope.space, title, brief],
            )?;
            tx.last_insert_rowid()
        };
        for source in sources {
            tx.query_row(
                "SELECT 1 FROM parts WHERE id=?1 AND space=?2",
                params![source.to_string(), scope.space],
                |_| Ok(()),
            )
            .optional()?
            .ok_or(Fault::Missing)?;
            tx.execute("INSERT OR IGNORE INTO links(topic,part,task) VALUES(?1,?2,(SELECT task FROM members WHERE run=?3))",params![topic,source.to_string(),scope.run.0])?;
        }
        tx.commit()?;
        self.topic(scope.space, topic)
    }
}

pub(super) fn board(db: &Connection, space: i64, run: &Run) -> Result<Value> {
    if let Some(task) = tasks::membership(db, run.id)? {
        return tasks::context(db, space, task, run.id);
    }
    let request: Option<String> = db
        .query_row(
            "SELECT request FROM anchors WHERE run=?1",
            [run.id.0],
            |r| r.get(0),
        )
        .optional()?;
    // The topic of a reported task carries its private summary. The report says what to tell.
    let reported = super::reports::task(db, run.id)?;
    let prompt: Prompt = match request {
        Some(request) if run.workflow == dux_protocol::workflow::CHAT => {
            serde_json::from_str(&request)?
        }
        // A report has no message of its own. Its goal finds the related topics and evidence.
        _ if reported.is_some() => Prompt::new("", run.task.clone()),
        _ => return Ok(Value::Null),
    };
    let mut data = serde_json::Map::new();
    let mut anchored_topics = Vec::new();
    if let Some(id) = prompt
        .reply_to
        .or_else(|| prompt.attention.as_ref()?.message_id)
    {
        let (message,links):(String,String)=db.query_row("SELECT message,(SELECT json_group_array(DISTINCT task) FROM links WHERE part=?1 AND task IS NOT NULL) FROM parts WHERE id=?1 AND space=?2",
            params![id.to_string(),space],|r|Ok((r.get(0)?,r.get(1)?)))?;
        let key = if prompt.reply_to.is_some() {
            "reply_to"
        } else {
            "draft_focus"
        };
        let mut message: Message = serde_json::from_str(&message)?;
        dux_agent::sources::excerpt(&mut message);
        let ids: Vec<i64> = serde_json::from_str(&links)?;
        anchored_topics = db
            .prepare("SELECT topic FROM links WHERE part=?1 ORDER BY rowid DESC LIMIT 4")?
            .query_map([id.to_string()], |r| r.get::<_, i64>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        data.insert(
            key.into(),
            json!({"message":message,"task_ids":ids,"topic_ids":anchored_topics}),
        );
    }
    let mut goals = db.prepare(
        "SELECT t.id,goal,state,revision,origin,substr(p.message->>'text',1,160)
         FROM tasks t LEFT JOIN parts p ON p.id=t.origin
         WHERE t.space=?1 AND state IN ('active','waiting','blocked') ORDER BY t.id DESC LIMIT 8",
    )?;
    let active = goals
        .query_map([space], |r| {
            Ok(json!({
                "id": r.get::<_, i64>(0)?,
                "goal": r.get::<_, String>(1)?,
                "state": r.get::<_, String>(2)?,
                "revision": r.get::<_, i64>(3)?,
                "message": {
                    "id": r.get::<_, String>(4)?,
                    "text": r.get::<_, Option<String>>(5)?,
                },
            }))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    if !active.is_empty() {
        data.insert("objectives".into(), json!(active));
    }
    let mut stmt=db.prepare("SELECT id,task FROM runs INDEXED BY runs_by_state CROSS JOIN space_runs ON id=run_id WHERE space_id=?1 AND id<?2 AND workflow='chat' AND state IN ('generating','awaiting_approval') ORDER BY id DESC LIMIT 4")?;
    let pending = stmt
        .query_map(params![space, run.id.0], |r| {
            Ok(json!({"run":r.get::<_,i64>(0)?,"instruction":r.get::<_,String>(1)?}))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    if !pending.is_empty() {
        data.insert("in_flight".into(), json!(pending));
    }
    let mut topics = candidates(db, space, None)?;
    if let Some(task) = reported {
        let mut own = db.prepare("SELECT 1 FROM links WHERE task=?1 AND topic=?2")?;
        let mut others = Vec::new();
        for topic in topics {
            if !own.exists([task, topic.id])? {
                others.push(topic);
            }
        }
        topics = others;
    }
    let mut hits = search(
        db,
        space,
        prompt
            .text
            .get(..prompt.text.floor_char_boundary(512))
            .ok_or(Fault::Missing)?,
        None,
        6,
    )?;
    hits.retain(|hit| {
        !run.chat
            .as_ref()
            .is_some_and(|c| c.messages.iter().any(|m| m.id == hit.message_id))
    });
    hits.truncate(3);
    for id in anchored_topics
        .iter()
        .chain(
            hits.iter()
                .filter(|_| reported.is_none())
                .flat_map(|hit| &hit.topics),
        )
        .take(8)
    {
        if !topics.iter().any(|t| t.id == *id) {
            topics.extend(candidates(db, space, Some(*id))?);
        }
    }
    dux_agent::routing::rank(&mut topics, &prompt.text, &hits, |topic| {
        anchored_topics.contains(&topic.id)
    });
    if !topics.is_empty() {
        data.insert(
            "candidates".into(),
            json!(
                topics
                    .iter()
                    .take(8)
                    .map(|t| json!({"id":t.id,"title":t.title,"brief":t.brief}))
                    .collect::<Vec<_>>()
            ),
        );
    }
    if !hits.is_empty() {
        data.insert("evidence".into(), json!(hits));
    }
    if let Some(attention) = prompt.attention {
        let mut stmt=db.prepare("SELECT id,substr(message->>'text',1,160) FROM parts WHERE space=?1 AND rowid>?2 AND run<>?3 AND id NOT IN (SELECT part FROM quiet) ORDER BY rowid DESC LIMIT 8")?;
        let unseen = stmt
            .query_map(params![space, attention.seen_through, run.id.0], |r| {
                Ok(json!({"id":r.get::<_,String>(0)?,"excerpt":r.get::<_,String>(1)?}))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        if !unseen.is_empty() {
            data.insert("after_draft".into(), json!(unseen));
        }
    }
    if data.is_empty() {
        return Ok(Value::Null);
    }
    Ok(Value::Object(data))
}
