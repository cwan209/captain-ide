/**
 * One git worktree per task (issue #58, minimal M2 version of §19.3): where it is, its branch and
 * the commit it was cut from. Bookkeeping like cleanup_jobs: the worktree itself lives on disk and
 * the daemon checks it there, so these rows carry no events and replay does not rebuild them.
 */
export const sql = /* sql */ `
CREATE TABLE worktrees (
  task_id    TEXT PRIMARY KEY REFERENCES tasks(id),
  repo       TEXT NOT NULL,
  path       TEXT NOT NULL UNIQUE,
  branch     TEXT NOT NULL,
  base_sha   TEXT NOT NULL,
  created_at TEXT NOT NULL,
  removed_at TEXT
) STRICT;
`;
