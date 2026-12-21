CREATE TABLE IF NOT EXISTS live_heads(
    space INTEGER PRIMARY KEY REFERENCES spaces(id),
    epoch TEXT NOT NULL DEFAULT (lower(hex(randomblob(16)))),
    seq INTEGER NOT NULL DEFAULT 0
) STRICT;
INSERT OR IGNORE INTO live_heads(space) SELECT id FROM spaces;
CREATE TABLE IF NOT EXISTS live_changes(
    space INTEGER NOT NULL REFERENCES live_heads(space),
    seq INTEGER NOT NULL,
    body TEXT NOT NULL,
    PRIMARY KEY(space,seq)
) STRICT, WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS live_previews(
    run INTEGER PRIMARY KEY REFERENCES runs(id),
    space INTEGER NOT NULL REFERENCES spaces(id),
    key INTEGER NOT NULL,
    message TEXT NOT NULL
) STRICT;
CREATE INDEX IF NOT EXISTS previews_by_space ON live_previews(space,key);
-- One index on runs(state,id) replaced these.
DROP INDEX IF EXISTS approvals;
DROP INDEX IF EXISTS queued_turns;
-- Streamed text is committed without waiting for the disk, so a power loss can drop its end.
-- A client that already saw it must not resume from positions the server will reuse.
UPDATE live_heads SET epoch=lower(hex(randomblob(16))) WHERE space IN (SELECT space FROM live_previews);
CREATE TEMP TRIGGER live_space AFTER INSERT ON spaces BEGIN
    INSERT INTO live_heads(space) VALUES(NEW.id);
    UPDATE live_heads SET seq=seq+1
        WHERE space IN (SELECT id FROM spaces WHERE directory IS NEW.directory);
    INSERT INTO live_changes
        SELECT space,seq,json_object('space',json_object('id',NEW.id,'name',NEW.name))
        FROM live_heads WHERE space IN (SELECT id FROM spaces WHERE directory IS NEW.directory);
END;
CREATE TEMP TRIGGER live_decision AFTER UPDATE OF snapshot ON runs
WHEN (OLD.state='awaiting_approval') != (NEW.state='awaiting_approval')
BEGIN
    UPDATE live_heads SET seq=seq+1 WHERE space=(SELECT space_id FROM space_runs WHERE run_id=NEW.id);
    INSERT INTO live_changes
        SELECT space,seq,json_object('needs_input',(
            SELECT count(*) FROM runs r INDEXED BY runs_by_state CROSS JOIN space_runs s
            WHERE r.state='awaiting_approval' AND r.id=s.run_id AND s.space_id=space))
        FROM live_heads WHERE space=(SELECT space_id FROM space_runs WHERE run_id=NEW.id);
END;
CREATE TEMP TRIGGER trim_live AFTER INSERT ON live_changes BEGIN
    DELETE FROM live_changes WHERE space=NEW.space AND seq<=NEW.seq-128;
END;

-- Local interfaces follow activity and task changes separately. Text appends
-- never invalidate the work page, and the public journal stays unchanged.
CREATE TABLE IF NOT EXISTS work_heads(
    space INTEGER PRIMARY KEY REFERENCES spaces(id),
    revision INTEGER NOT NULL DEFAULT 0,
    tasks INTEGER NOT NULL DEFAULT 0
) STRICT;
INSERT OR IGNORE INTO work_heads(space) SELECT id FROM spaces;
CREATE TEMP TRIGGER work_space AFTER INSERT ON spaces BEGIN
    INSERT INTO work_heads(space) VALUES(NEW.id);
    UPDATE work_heads SET revision=revision+1 WHERE NEW.directory IS NULL
        AND space!=NEW.id AND space IN (SELECT id FROM spaces WHERE directory IS NULL);
END;
CREATE TEMP TRIGGER work_activity AFTER INSERT ON activity BEGIN
    UPDATE work_heads SET revision=revision+1,
        tasks=tasks+EXISTS(SELECT 1 FROM members WHERE run=NEW.run_id)
        WHERE space=(SELECT space_id FROM space_runs WHERE run_id=NEW.run_id);
END;
-- Every personal conversation lists the others under their folders.
CREATE TEMP TRIGGER work_folder AFTER INSERT ON folders BEGIN
    UPDATE work_heads SET revision=revision+1
        WHERE space IN (SELECT id FROM spaces WHERE directory IS NULL);
END;
CREATE TEMP TRIGGER work_folder_removed AFTER DELETE ON folders BEGIN
    UPDATE work_heads SET revision=revision+1
        WHERE space IN (SELECT id FROM spaces WHERE directory IS NULL);
END;
CREATE TEMP TRIGGER work_state AFTER UPDATE OF snapshot ON runs
WHEN OLD.state!=NEW.state BEGIN
    UPDATE work_heads SET revision=revision+1,
        tasks=tasks+EXISTS(SELECT 1 FROM members WHERE run=NEW.id)
        WHERE space=(SELECT space_id FROM space_runs WHERE run_id=NEW.id);
END;
CREATE TEMP TRIGGER work_task AFTER UPDATE ON tasks BEGIN
    UPDATE work_heads SET revision=revision+1,tasks=tasks+1 WHERE space=NEW.space;
END;
-- Every Space shows what waits for the user anywhere, so these changes reach all of them.
CREATE TEMP TRIGGER work_blocked AFTER UPDATE OF state ON tasks
WHEN (OLD.state='blocked')!=(NEW.state='blocked') BEGIN
    UPDATE work_heads SET revision=revision+1 WHERE space!=NEW.space;
END;
CREATE TEMP TRIGGER work_asking AFTER UPDATE OF snapshot ON runs
WHEN (OLD.state='awaiting_approval')!=(NEW.state='awaiting_approval') BEGIN
    UPDATE work_heads SET revision=revision+1
        WHERE space!=(SELECT space_id FROM space_runs WHERE run_id=NEW.id);
END;
CREATE TEMP TRIGGER work_event AFTER INSERT ON task_events BEGIN
    UPDATE work_heads SET revision=revision+1,tasks=tasks+1
        WHERE space=(SELECT space FROM tasks WHERE id=NEW.task);
END;
CREATE TEMP TRIGGER work_part AFTER INSERT ON parts BEGIN
    UPDATE work_heads SET revision=revision+1 WHERE space=NEW.space;
END;
