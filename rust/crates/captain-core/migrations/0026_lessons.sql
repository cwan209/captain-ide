-- Lessons from finished tasks (protocol 1.56). repo and task_title are copies: a kept lesson
-- outlives its task.
CREATE TABLE lessons (
  id TEXT PRIMARY KEY,
  repo TEXT NOT NULL,
  kind TEXT NOT NULL CHECK (kind IN ('rule', 'pitfall', 'fact')),
  title TEXT NOT NULL,
  body TEXT NOT NULL,
  evidence TEXT NOT NULL,
  state TEXT NOT NULL DEFAULT 'proposed' CHECK (state IN ('proposed', 'kept')),
  task_id TEXT NOT NULL,
  task_title TEXT NOT NULL,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL
);
CREATE INDEX lessons_repo ON lessons(repo, state);
CREATE INDEX lessons_task ON lessons(task_id);

-- Which finished trees were read for lessons, and when. One that changed since is read again.
CREATE TABLE lesson_looks (
  task_id TEXT PRIMARY KEY,
  looked_at TEXT NOT NULL,
  tries INTEGER NOT NULL DEFAULT 0
);
-- Turning lessons on is about what finishes from then on: nobody asked to pay for years of old
-- trees, however soon after this upgrade it is turned on.
INSERT INTO lesson_looks (task_id, looked_at)
  SELECT id, strftime('%Y-%m-%dT%H:%M:%fZ', 'now') FROM tasks
  WHERE parent_id IS NULL AND (intent = 'done' OR archived_at IS NOT NULL);
