-- One table to track every ingested file.
-- Before: `ingestions` tracked the default dimensions (the `aggregates` table)
-- and `set_ingestions` tracked every other set.
-- After: `ingestions` tracks all of them, with `table_name` saying which
-- aggregates table each file went into. The old rows stay in `ingestions_old`
-- as a backup; the program no longer uses that table.

ALTER TABLE ingestions RENAME TO ingestions_old;

ALTER TABLE set_ingestions RENAME TO ingestions;

INSERT INTO ingestions
    (table_name, hash, url, started_at, finished_at, games, duration_ms, status)
SELECT
    'aggregates', hash, url, started_at, finished_at, games, duration_ms, status
FROM ingestions_old;
