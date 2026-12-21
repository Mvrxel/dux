-- What a model said and was told between steps. The results of its calls stay in code_calls.
CREATE TABLE IF NOT EXISTS transcript(
    run INTEGER NOT NULL REFERENCES runs(id), seq INTEGER NOT NULL, attempt TEXT NOT NULL,
    items TEXT NOT NULL CHECK (json_valid(items)), message TEXT,
    at INTEGER NOT NULL DEFAULT (unixepoch()),
    PRIMARY KEY(run,seq)
) STRICT;
-- Instructions the user added that the model has not read yet.
CREATE TABLE IF NOT EXISTS steers(
    id INTEGER PRIMARY KEY, run INTEGER NOT NULL REFERENCES runs(id),
    message TEXT UNIQUE NOT NULL, text TEXT NOT NULL
) STRICT;
CREATE INDEX IF NOT EXISTS steers_by_run ON steers(run);
-- Runs a stopped server left unfinished, and how often each was picked up again.
CREATE TABLE IF NOT EXISTS restarts(
    run INTEGER PRIMARY KEY REFERENCES runs(id), count INTEGER NOT NULL, waiting INTEGER NOT NULL
) STRICT;
CREATE INDEX IF NOT EXISTS waiting_restarts ON restarts(run) WHERE waiting=1;

-- Many paths end a run, so its bookkeeping follows the stored state. A stopped run keeps its
-- steps, because the user can continue it. A completed one cannot continue.
CREATE TEMP TRIGGER run_ended AFTER UPDATE OF snapshot ON runs
WHEN NEW.state IN ('completed','failed','cancelled','interrupted') AND OLD.state!=NEW.state BEGIN
    DELETE FROM restarts WHERE run=NEW.id;
END;
CREATE TEMP TRIGGER run_completed AFTER UPDATE OF snapshot ON runs
WHEN NEW.state='completed' AND OLD.state!=NEW.state BEGIN
    DELETE FROM transcript WHERE run=NEW.id;
    DELETE FROM steers WHERE run=NEW.id;
END;
