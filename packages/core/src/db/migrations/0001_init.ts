/**
 * §5.1–§5.4: the tables core writes in M1. Later tables (plans, verdicts, comments, wiki, sources …) arrive
 * as their own migrations together with the commands that write them.
 *
 * Kept as a TS string rather than a .sql file so the daemon bundle (esbuild) carries it without a
 * file loader or a path lookup at runtime.
 */
export const sql = /* sql */ `
CREATE TABLE events (
  seq        INTEGER PRIMARY KEY AUTOINCREMENT,
  ts         TEXT NOT NULL,
  actor      TEXT NOT NULL,
  type       TEXT NOT NULL,
  entity     TEXT NOT NULL,
  entity_id  TEXT NOT NULL,
  payload    TEXT NOT NULL,
  cmd_id     TEXT
) STRICT;
CREATE INDEX events_entity ON events(entity, entity_id, seq);
CREATE INDEX events_cmd ON events(cmd_id);

CREATE TABLE idempotency (
  actor       TEXT NOT NULL,
  key         TEXT NOT NULL,
  method      TEXT NOT NULL,
  params_hash TEXT NOT NULL,
  result      TEXT NOT NULL,
  ts          TEXT NOT NULL,
  PRIMARY KEY (actor, key)
) STRICT;

CREATE TABLE meta (k TEXT PRIMARY KEY, v TEXT NOT NULL) STRICT;

CREATE TABLE tasks (
  id            TEXT PRIMARY KEY,
  parent_id     TEXT REFERENCES tasks(id),
  ord           REAL NOT NULL,
  title         TEXT NOT NULL,
  brief         TEXT NOT NULL DEFAULT '',
  acceptance    TEXT NOT NULL DEFAULT '',
  phase         TEXT NOT NULL CHECK (phase IN ('draft', 'approved')),
  archived_at   TEXT,
  intent        TEXT NOT NULL CHECK (intent IN ('todo', 'blocked', 'verify', 'done', 'cancelled')),
  model         TEXT,
  effort        TEXT,
  size          TEXT CHECK (size IN ('S', 'M', 'L')),
  leader_run_id TEXT REFERENCES runs(id),
  picked_run_id TEXT REFERENCES runs(id),
  version       INTEGER NOT NULL DEFAULT 0,
  created_at    TEXT NOT NULL,
  updated_at    TEXT NOT NULL
) STRICT;
CREATE INDEX tasks_parent ON tasks(parent_id, ord);

CREATE TABLE task_deps (
  blocker_id TEXT NOT NULL REFERENCES tasks(id),
  blocked_id TEXT NOT NULL REFERENCES tasks(id),
  PRIMARY KEY (blocker_id, blocked_id),
  CHECK (blocker_id <> blocked_id)
) STRICT;
CREATE INDEX task_deps_blocked ON task_deps(blocked_id);

CREATE TABLE runs (
  id               TEXT PRIMARY KEY,
  task_id          TEXT REFERENCES tasks(id),
  role             TEXT NOT NULL CHECK (role IN ('captain', 'leader', 'worker', 'verifier')),
  adapter          TEXT NOT NULL,
  model            TEXT NOT NULL,
  effort           TEXT,
  cwd              TEXT NOT NULL,
  session_ref      TEXT,
  resumed_from     TEXT REFERENCES runs(id),
  pid              INTEGER,
  pgid             INTEGER,
  sid              INTEGER,
  pid_start        TEXT,
  daemon_epoch     INTEGER,
  state            TEXT NOT NULL,
  confidence       TEXT NOT NULL CHECK (confidence IN ('certain', 'guessed')),
  taken_over       INTEGER NOT NULL DEFAULT 0,
  run_token        TEXT NOT NULL,
  last_signal      TEXT,
  last_signal_at   TEXT,
  last_output_at   TEXT,
  log_path         TEXT NOT NULL,
  tokens_in        INTEGER NOT NULL DEFAULT 0,
  tokens_out       INTEGER NOT NULL DEFAULT 0,
  cost_usd         REAL,
  cost_is_estimate INTEGER NOT NULL DEFAULT 1,
  ctx_tokens       INTEGER,
  ctx_window       INTEGER,
  ctx_pct          REAL,
  diff_stat        TEXT,
  exit_code        INTEGER,
  created_at       TEXT NOT NULL,
  started_at       TEXT,
  ended_at         TEXT
) STRICT;
CREATE INDEX runs_task ON runs(task_id, id);
CREATE INDEX runs_state ON runs(state);
CREATE UNIQUE INDEX runs_token ON runs(run_token) WHERE run_token <> '';

CREATE TABLE asks (
  id               TEXT PRIMARY KEY,
  task_id          TEXT REFERENCES tasks(id),
  run_id           TEXT REFERENCES runs(id),
  kind             TEXT NOT NULL,
  route_to         TEXT NOT NULL,
  author           TEXT NOT NULL,
  body             TEXT NOT NULL,
  answer           TEXT,
  decision_wiki_id TEXT,
  state            TEXT NOT NULL CHECK (state IN ('open', 'answered', 'dismissed')),
  created_at       TEXT NOT NULL,
  answered_at      TEXT
) STRICT;
CREATE INDEX asks_task ON asks(task_id);
CREATE INDEX asks_open ON asks(state, route_to);
`;
