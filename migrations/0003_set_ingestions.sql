-- Ingestion tracking for dimension sets other than the default.
-- The default set keeps using `ingestions`; every other set writes to its own
-- aggregates table (named in table_name) and is tracked here.
CREATE TABLE IF NOT EXISTS set_ingestions (
  table_name  VARCHAR(100) NOT NULL,    -- the aggregates table this file went into
  hash        VARCHAR(64)  NOT NULL,    -- sha256 hex of the compressed file
  url         TEXT         NOT NULL,    -- remote URL or local file path
  started_at  TEXT,
  finished_at TEXT,
  games       BIGINT       DEFAULT 0,
  duration_ms BIGINT       DEFAULT 0,
  status      VARCHAR(16)  NOT NULL,    -- 'success' | 'failed' | 'started'
  PRIMARY KEY (table_name, hash)
);
