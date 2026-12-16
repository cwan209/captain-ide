/** §5.3 verdicts: each verification of a task's work, by the verify commands or a verifier agent. */
export const sql = /* sql */ `
CREATE TABLE verdicts (
  id              TEXT PRIMARY KEY,
  task_id         TEXT NOT NULL REFERENCES tasks(id),
  run_id          TEXT REFERENCES runs(id),
  verifier_run_id TEXT REFERENCES runs(id),
  stage           TEXT NOT NULL CHECK (stage IN ('commands', 'verifier')),
  result          TEXT NOT NULL CHECK (result IN ('pass', 'partial', 'fail')),
  passed          INTEGER,
  total           INTEGER,
  summary         TEXT NOT NULL,
  created_at      TEXT NOT NULL
) STRICT;
CREATE INDEX verdicts_task ON verdicts (task_id, created_at);
`;
