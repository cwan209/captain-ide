/** §14.3–14.4: polled sources, their last snapshot per item, and the subscriptions on them. */
export const sql = /* sql */ `
CREATE TABLE sources (
  id             TEXT PRIMARY KEY,
  name           TEXT NOT NULL UNIQUE,
  kind           TEXT NOT NULL,
  config         TEXT NOT NULL,
  watch          TEXT,
  interval_sec   INTEGER NOT NULL CHECK (interval_sec >= 60),
  enabled        INTEGER NOT NULL DEFAULT 1,
  state          TEXT NOT NULL DEFAULT 'ok' CHECK (state IN ('ok', 'error', 'backoff')),
  last_error     TEXT,
  last_polled_at TEXT,
  created_at     TEXT NOT NULL
) STRICT;

CREATE TABLE watch_state (
  source_id TEXT NOT NULL REFERENCES sources(id),
  item_key  TEXT NOT NULL,
  snapshot  TEXT NOT NULL,
  version   TEXT,
  seen_keys TEXT NOT NULL,
  polled_at TEXT NOT NULL,
  PRIMARY KEY (source_id, item_key)
) STRICT;

CREATE TABLE subscriptions (
  id         TEXT PRIMARY KEY,
  task_id    TEXT REFERENCES tasks(id),
  source_id  TEXT REFERENCES sources(id),
  match      TEXT NOT NULL,
  actions    TEXT NOT NULL,
  created_by TEXT NOT NULL,
  until      TEXT NOT NULL DEFAULT 'task_closed',
  paused     INTEGER NOT NULL DEFAULT 0,
  created_at TEXT NOT NULL
) STRICT;
CREATE INDEX subscriptions_task ON subscriptions(task_id);
`;
