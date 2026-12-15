/**
 * §11 checkpoint/prime: what a fresh Captain session carries on from. The latest row is
 * `last_checkpoint_at`; a row with rotate = 1 also says its run's session is not to be resumed.
 */
export const sql = /* sql */ `
CREATE TABLE checkpoints (
  id         TEXT PRIMARY KEY,
  created_at TEXT NOT NULL,
  run_id     TEXT,
  note       TEXT NOT NULL,
  digest     TEXT NOT NULL,
  rotate     INTEGER NOT NULL
) STRICT;
`;
