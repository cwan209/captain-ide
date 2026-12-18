
ALTER TABLE worktrees ADD COLUMN merged_sha TEXT;
CREATE TABLE task_commits (
  task_id    TEXT NOT NULL REFERENCES tasks(id),
  sha        TEXT NOT NULL,
  run_id     TEXT REFERENCES runs(id),
  created_at TEXT NOT NULL,
  PRIMARY KEY (task_id, sha)
) STRICT;
