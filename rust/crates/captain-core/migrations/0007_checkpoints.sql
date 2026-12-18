
CREATE TABLE checkpoints (
  id         TEXT PRIMARY KEY,
  created_at TEXT NOT NULL,
  run_id     TEXT,
  note       TEXT NOT NULL,
  digest     TEXT NOT NULL,
  rotate     INTEGER NOT NULL
) STRICT;
