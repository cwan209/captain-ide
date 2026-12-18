
CREATE TABLE plans (
  task_id TEXT PRIMARY KEY REFERENCES tasks(id),
  prose TEXT NOT NULL,
  version INTEGER NOT NULL,
  updated_at TEXT NOT NULL
);

CREATE TABLE comment_threads (
  id TEXT PRIMARY KEY,
  task_id TEXT NOT NULL,
  root_id TEXT NOT NULL,
  field TEXT NOT NULL,
  quote TEXT NOT NULL,
  prefix TEXT NOT NULL,
  suffix TEXT NOT NULL,
  state TEXT NOT NULL CHECK (state IN ('open', 'resolved')),
  label TEXT,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL
);
CREATE INDEX comment_threads_task ON comment_threads(task_id);
CREATE INDEX comment_threads_root ON comment_threads(root_id);

CREATE TABLE comments (
  id TEXT PRIMARY KEY,
  thread_id TEXT NOT NULL REFERENCES comment_threads(id),
  author TEXT NOT NULL,
  body TEXT NOT NULL,
  created_at TEXT NOT NULL
);
CREATE INDEX comments_thread ON comments(thread_id);
