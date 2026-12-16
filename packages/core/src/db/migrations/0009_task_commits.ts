/**
 * §19.3 integration branches: which commits belong to which task (scanned from each worktree), and
 * the merge commit a finished subtask left on its parent's branch. Bookkeeping like worktrees: git
 * holds the truth, so these rows carry no events and replay does not rebuild them.
 */
export const sql = /* sql */ `
ALTER TABLE worktrees ADD COLUMN merged_sha TEXT;
CREATE TABLE task_commits (
  task_id    TEXT NOT NULL REFERENCES tasks(id),
  sha        TEXT NOT NULL,
  run_id     TEXT REFERENCES runs(id),
  created_at TEXT NOT NULL,
  PRIMARY KEY (task_id, sha)
) STRICT;
`;
