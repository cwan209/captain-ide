/** §5.9: file cleanup left to do after a task delete commits. The daemon works through it. */
export const sql = /* sql */ `
CREATE TABLE cleanup_jobs (
  id         TEXT PRIMARY KEY,
  created_at TEXT NOT NULL,
  items      TEXT NOT NULL,
  state      TEXT NOT NULL CHECK (state IN ('pending', 'done', 'needs_attention'))
) STRICT;
CREATE INDEX cleanup_jobs_state ON cleanup_jobs(state);
`;
