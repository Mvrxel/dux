-- Names are unique within a project. The engine checks them, since folders have their own table.
DROP INDEX IF EXISTS personal_names;
CREATE TABLE IF NOT EXISTS profile (
 singleton INTEGER PRIMARY KEY CHECK(singleton=1),
 server_id TEXT NOT NULL, generation TEXT NOT NULL,
 main INTEGER NOT NULL REFERENCES spaces(id), model TEXT NOT NULL
) STRICT;
CREATE TABLE IF NOT EXISTS robots (
 space INTEGER PRIMARY KEY REFERENCES spaces(id),
 avatar INTEGER NOT NULL, instructions TEXT NOT NULL
) STRICT;
CREATE TABLE IF NOT EXISTS turns (
 run INTEGER PRIMARY KEY REFERENCES runs(id),
 boundary INTEGER NOT NULL,
 opening TEXT UNIQUE REFERENCES parts(id) DEFERRABLE INITIALLY DEFERRED
) STRICT;

-- Where the history of a conversation begins, for runs that read it up to `since` or further. Each
-- cut adds a row, so an older run that continues reads the history as it was.
CREATE TABLE IF NOT EXISTS windows (
 space INTEGER NOT NULL REFERENCES spaces(id), since INTEGER NOT NULL, start INTEGER NOT NULL,
 PRIMARY KEY(space,since)
) STRICT, WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS project_links (
 space INTEGER NOT NULL REFERENCES spaces(id), project INTEGER NOT NULL REFERENCES spaces(id),
 grant_id TEXT NOT NULL UNIQUE, PRIMARY KEY(space,project)
) STRICT;
CREATE TABLE IF NOT EXISTS proposals (
 id TEXT PRIMARY KEY, run INTEGER NOT NULL REFERENCES turns(run),
 detail TEXT NOT NULL, expires INTEGER NOT NULL, state TEXT NOT NULL,
 grant_id TEXT, progress TEXT NOT NULL DEFAULT 'waiting', result TEXT
) STRICT;
CREATE INDEX IF NOT EXISTS proposal_runs ON proposals(run);
CREATE INDEX IF NOT EXISTS pending_proposals ON proposals(expires) WHERE state='pending';

CREATE TABLE IF NOT EXISTS devices (
 id TEXT PRIMARY KEY, name TEXT NOT NULL, access TEXT NOT NULL,
 certificate BLOB NOT NULL UNIQUE, expires INTEGER
) STRICT;

-- A conversation can work in one folder. Each run keeps the folder it started in.
CREATE TABLE IF NOT EXISTS folders (
 space INTEGER PRIMARY KEY REFERENCES spaces(id), directory TEXT NOT NULL
) STRICT;
CREATE TABLE IF NOT EXISTS run_folders (
 run INTEGER PRIMARY KEY REFERENCES runs(id), directory TEXT NOT NULL
) STRICT;
CREATE TABLE IF NOT EXISTS settings (
 singleton INTEGER PRIMARY KEY CHECK(singleton=1), approvals TEXT NOT NULL
) STRICT;
INSERT OR IGNORE INTO settings VALUES(1,'auto');
