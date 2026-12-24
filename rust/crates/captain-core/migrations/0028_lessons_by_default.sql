-- Lessons are on unless turned off since this version (Luke 12/24), and nobody asked to pay for what
-- finished before it.
INSERT INTO lesson_looks (task_id, looked_at)
  SELECT id, strftime('%Y-%m-%dT%H:%M:%fZ', 'now') FROM tasks
  WHERE parent_id IS NULL AND (intent = 'done' OR archived_at IS NOT NULL)
  ON CONFLICT(task_id) DO UPDATE SET looked_at = excluded.looked_at, tries = 0;
