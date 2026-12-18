
CREATE TABLE worktrees (
  task_id    TEXT PRIMARY KEY REFERENCES tasks(id),
  repo       TEXT NOT NULL,
  path       TEXT NOT NULL UNIQUE,
  branch     TEXT NOT NULL,
  base_sha   TEXT NOT NULL,
  created_at TEXT NOT NULL,
  removed_at TEXT
) STRICT;
