-- The weekly tidy-up of lessons (protocol 1.70). SQLite cannot change a CHECK, so the table is made
-- again to let a lesson be 'removed'.
CREATE TABLE lessons_new (
  id TEXT PRIMARY KEY,
  repo TEXT NOT NULL,
  kind TEXT NOT NULL CHECK (kind IN ('rule', 'pitfall', 'fact')),
  title TEXT NOT NULL,
  body TEXT NOT NULL,
  evidence TEXT NOT NULL,
  state TEXT NOT NULL DEFAULT 'kept' CHECK (state IN ('proposed', 'kept', 'removed')),
  task_id TEXT NOT NULL,
  task_title TEXT NOT NULL,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL,
  -- 1: the person kept, reworded or brought it back, so the tidy-up leaves it alone.
  by_person INTEGER NOT NULL DEFAULT 0,
  removed_why TEXT
);
INSERT INTO lessons_new (id, repo, kind, title, body, evidence, state, task_id, task_title, created_at, updated_at)
  SELECT id, repo, kind, title, body, evidence, state, task_id, task_title, created_at, updated_at FROM lessons;
DROP TABLE lessons;
ALTER TABLE lessons_new RENAME TO lessons;
CREATE INDEX lessons_repo ON lessons(repo, state);
CREATE INDEX lessons_task ON lessons(task_id);

CREATE TABLE lesson_tidies (
  repo TEXT PRIMARY KEY,
  tidied_at TEXT NOT NULL
);
