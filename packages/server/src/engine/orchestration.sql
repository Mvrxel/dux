CREATE TABLE IF NOT EXISTS tasks(
 id INTEGER PRIMARY KEY, space INTEGER NOT NULL REFERENCES spaces(id), origin TEXT NOT NULL,
 goal TEXT NOT NULL, state TEXT NOT NULL DEFAULT 'active', revision INTEGER NOT NULL DEFAULT 1,
 model TEXT NOT NULL, owner INTEGER REFERENCES runs(id), notify TEXT NOT NULL, summary TEXT,
 turns INTEGER NOT NULL DEFAULT 0, wake INTEGER NOT NULL DEFAULT 0, cursor INTEGER NOT NULL DEFAULT 0,
 waiting TEXT, workflow TEXT, input TEXT, direct INTEGER NOT NULL DEFAULT 0
) STRICT;
CREATE INDEX IF NOT EXISTS task_owner ON tasks(owner);
CREATE INDEX IF NOT EXISTS task_space ON tasks(space,id);
CREATE TABLE IF NOT EXISTS members(
 run INTEGER PRIMARY KEY REFERENCES runs(id), task INTEGER NOT NULL REFERENCES tasks(id),
 role TEXT NOT NULL, parent INTEGER REFERENCES runs(id), outcome TEXT, question TEXT, peers TEXT NOT NULL DEFAULT '[]'
) STRICT;
CREATE INDEX IF NOT EXISTS members_task ON members(task,run);
CREATE INDEX IF NOT EXISTS members_parent ON members(parent);
CREATE TABLE IF NOT EXISTS receipts(
 id TEXT PRIMARY KEY, intent TEXT NOT NULL, reply TEXT NOT NULL
) STRICT;
CREATE TABLE IF NOT EXISTS task_events(
 id TEXT UNIQUE NOT NULL, task INTEGER NOT NULL REFERENCES tasks(id), seq INTEGER NOT NULL,
 kind TEXT NOT NULL, payload TEXT NOT NULL, PRIMARY KEY(task,seq)
) STRICT;
CREATE TABLE IF NOT EXISTS inbox(
 id TEXT PRIMARY KEY, task INTEGER NOT NULL REFERENCES tasks(id), sender INTEGER NOT NULL,
 target INTEGER NOT NULL, text TEXT NOT NULL, expires INTEGER, answer TEXT, delivered INTEGER NOT NULL DEFAULT 0
) STRICT;
CREATE INDEX IF NOT EXISTS recipient ON inbox(task,target);
-- A target of 0 in the inbox addresses whichever run coordinates the task.
CREATE TABLE IF NOT EXISTS reports(
 id INTEGER PRIMARY KEY, task INTEGER NOT NULL REFERENCES tasks(id), kind TEXT NOT NULL, parts TEXT NOT NULL,
 run INTEGER REFERENCES runs(id), sent INTEGER NOT NULL DEFAULT 0
) STRICT;
CREATE INDEX IF NOT EXISTS unsent_reports ON reports(id) WHERE sent=0;
CREATE INDEX IF NOT EXISTS report_runs ON reports(run) WHERE run IS NOT NULL;
CREATE TABLE IF NOT EXISTS anchors(
 run INTEGER PRIMARY KEY REFERENCES runs(id), request TEXT NOT NULL, deferred INTEGER REFERENCES runs(id)
) STRICT;
CREATE TABLE IF NOT EXISTS parts(
 id TEXT PRIMARY KEY, space INTEGER NOT NULL REFERENCES spaces(id), run INTEGER NOT NULL REFERENCES runs(id),
 group_id TEXT NOT NULL, message TEXT NOT NULL
) STRICT;
CREATE INDEX IF NOT EXISTS parts_space ON parts(space);
CREATE INDEX IF NOT EXISTS parts_run ON parts(run);
CREATE TABLE IF NOT EXISTS topics(
 id INTEGER PRIMARY KEY, space INTEGER NOT NULL REFERENCES spaces(id), title TEXT NOT NULL, brief TEXT NOT NULL
) STRICT;
CREATE INDEX IF NOT EXISTS topics_space ON topics(space,id);
CREATE TABLE IF NOT EXISTS links(
 topic INTEGER NOT NULL REFERENCES topics(id), part TEXT NOT NULL REFERENCES parts(id), task INTEGER REFERENCES tasks(id),
 UNIQUE(topic,part)
) STRICT;
CREATE INDEX IF NOT EXISTS links_part ON links(part);
CREATE INDEX IF NOT EXISTS links_task ON links(task) WHERE task IS NOT NULL;
CREATE TABLE IF NOT EXISTS definitions(
 space INTEGER NOT NULL REFERENCES spaces(id), name TEXT NOT NULL, version INTEGER NOT NULL, definition TEXT NOT NULL,
 PRIMARY KEY(space,name,version)
) STRICT;
CREATE TABLE IF NOT EXISTS steps(
 task INTEGER NOT NULL REFERENCES tasks(id), name TEXT NOT NULL, spec TEXT NOT NULL, state TEXT NOT NULL DEFAULT 'pending',
 run INTEGER UNIQUE REFERENCES runs(id), output TEXT, PRIMARY KEY(task,name)
) STRICT;
CREATE TABLE IF NOT EXISTS hooks(
 id TEXT PRIMARY KEY, space INTEGER NOT NULL REFERENCES spaces(id), task INTEGER REFERENCES tasks(id),
 event TEXT NOT NULL, script TEXT NOT NULL, allowed TEXT
) STRICT;
CREATE TABLE IF NOT EXISTS deliveries(
 event TEXT NOT NULL REFERENCES task_events(id), consumer TEXT NOT NULL, script TEXT, allowed TEXT, result TEXT, followup TEXT, run INTEGER REFERENCES runs(id), PRIMARY KEY(event,consumer)
) STRICT;
CREATE INDEX IF NOT EXISTS pending_deliveries ON deliveries(result) WHERE result IS NULL;
CREATE TABLE IF NOT EXISTS checks(
 connector TEXT NOT NULL, task INTEGER NOT NULL REFERENCES tasks(id), repository TEXT NOT NULL,
 revision TEXT NOT NULL, build TEXT NOT NULL, result TEXT,
 PRIMARY KEY(connector,task,repository,revision,build)
) STRICT;
CREATE TABLE IF NOT EXISTS received(
 connector TEXT NOT NULL, id TEXT NOT NULL, PRIMARY KEY(connector,id)
) STRICT;
CREATE TABLE IF NOT EXISTS notifications(
 event TEXT NOT NULL REFERENCES task_events(id), connector TEXT NOT NULL, attempts INTEGER NOT NULL DEFAULT 0,
 due INTEGER NOT NULL DEFAULT 0, PRIMARY KEY(event,connector)
) STRICT;
CREATE TEMP TABLE destinations(name TEXT PRIMARY KEY,space INTEGER NOT NULL) STRICT;
CREATE TEMP TABLE sources(name TEXT PRIMARY KEY,space INTEGER NOT NULL) STRICT;
CREATE INDEX IF NOT EXISTS followups ON deliveries(followup) WHERE followup IS NOT NULL AND run IS NULL;

-- A trigger starts a workflow when a matching event arrives.
CREATE TABLE IF NOT EXISTS triggers(
 id TEXT PRIMARY KEY, space INTEGER NOT NULL REFERENCES spaces(id), task INTEGER REFERENCES tasks(id),
 event TEXT NOT NULL, outcome TEXT, workflow TEXT NOT NULL
) STRICT;
-- Schedules and triggers queue a launch in the transaction that observed the cause. The unique key
-- makes a repeated cause start nothing.
CREATE TABLE IF NOT EXISTS launches(
 id INTEGER PRIMARY KEY, source TEXT NOT NULL, cause TEXT NOT NULL, space INTEGER NOT NULL REFERENCES spaces(id),
 workflow TEXT NOT NULL, input TEXT NOT NULL, notify TEXT NOT NULL, at INTEGER NOT NULL DEFAULT (unixepoch()), started INTEGER,
 task INTEGER REFERENCES tasks(id), failure TEXT, UNIQUE(source,cause)
) STRICT;
CREATE INDEX IF NOT EXISTS queued_launches ON launches(id) WHERE task IS NULL AND failure IS NULL;
CREATE INDEX IF NOT EXISTS launched_tasks ON launches(task) WHERE task IS NOT NULL;
-- Messages that anchor automatic work. Nobody wrote them, so conversations leave them out.
CREATE TABLE IF NOT EXISTS quiet(part TEXT PRIMARY KEY REFERENCES parts(id)) STRICT, WITHOUT ROWID;
