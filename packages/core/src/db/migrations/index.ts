import { sql as init } from './0001_init.ts';
import { sql as cleanupJobs } from './0002_cleanup_jobs.ts';
import { sql as worktrees } from './0003_worktrees.ts';

export interface Migration {
  version: number;
  name: string;
  sql: string;
}

/** Append only. Never edit a migration that has shipped: add the next one. */
export const MIGRATIONS: readonly Migration[] = [
  { version: 1, name: 'init', sql: init },
  { version: 2, name: 'cleanup_jobs', sql: cleanupJobs },
  { version: 3, name: 'worktrees', sql: worktrees },
];
