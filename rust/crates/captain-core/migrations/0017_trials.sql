-- Model trials (§21): one leaf task run by several model/effort variants, each judged the same way.
-- First Rust-only migration: the frozen TS daemon refuses a database at this version.
CREATE TABLE trials (
  id TEXT PRIMARY KEY,
  task_id TEXT NOT NULL REFERENCES tasks(id),
  brief_snapshot TEXT NOT NULL,
  brief_hash TEXT NOT NULL,
  base_sha TEXT NOT NULL,
  budget_usd REAL NOT NULL CHECK (budget_usd > 0),
  verifier_model TEXT NOT NULL,
  state TEXT NOT NULL CHECK (state IN ('running', 'done', 'stopped', 'picked')),
  picked_variant INTEGER,
  pick_reason TEXT,
  picked_at TEXT,
  created_by TEXT NOT NULL,
  created_at TEXT NOT NULL,
  ended_at TEXT
);
CREATE INDEX trials_task ON trials(task_id);

CREATE TABLE trial_variants (
  trial_id TEXT NOT NULL REFERENCES trials(id),
  variant INTEGER NOT NULL CHECK (variant >= 1),
  model TEXT NOT NULL,
  effort TEXT,
  branch TEXT NOT NULL,
  worktree_path TEXT NOT NULL,
  run_id TEXT,
  outcome TEXT NOT NULL DEFAULT 'running'
    CHECK (outcome IN ('running', 'finished', 'failed', 'over_budget', 'stopped', 'asked')),
  commands TEXT CHECK (commands IN ('pass', 'fail', 'none')),
  verdict TEXT CHECK (verdict IN ('pass', 'partial', 'fail')),
  passed INTEGER,
  total INTEGER,
  verdict_summary TEXT,
  cost_usd REAL,
  duration_sec REAL,
  turns INTEGER,
  asks INTEGER NOT NULL DEFAULT 0,
  diff_files INTEGER,
  diff_insertions INTEGER,
  diff_deletions INTEGER,
  ended_at TEXT,
  PRIMARY KEY (trial_id, variant)
);

-- No foreign key to tasks: the history outlives the task (§21.5).
CREATE TABLE trial_results (
  trial_id TEXT NOT NULL,
  variant INTEGER NOT NULL,
  task_id TEXT NOT NULL,
  model TEXT NOT NULL,
  effort TEXT,
  size TEXT,
  outcome TEXT NOT NULL,
  verdict TEXT,
  passed INTEGER,
  total INTEGER,
  cost_usd REAL,
  duration_sec REAL,
  created_at TEXT NOT NULL,
  PRIMARY KEY (trial_id, variant)
);
CREATE INDEX trial_results_created ON trial_results(created_at);

ALTER TABLE runs ADD COLUMN trial_id TEXT REFERENCES trials(id);
ALTER TABLE runs ADD COLUMN variant INTEGER;
