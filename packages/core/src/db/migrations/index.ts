import { sql as init } from './0001_init.ts';
import { sql as cleanupJobs } from './0002_cleanup_jobs.ts';
import { sql as askRequestId } from './0003_ask_request_id.ts';
import { sql as worktrees } from './0004_worktrees.ts';
import { sql as captainMessages } from './0005_captain_messages.ts';
import { sql as sources } from './0006_sources.ts';
import { sql as checkpoints } from './0007_checkpoints.ts';
import { sql as verdicts } from './0008_verdicts.ts';
import { sql as taskCommits } from './0009_task_commits.ts';
import { sql as taskRepo } from './0010_task_repo.ts';
import { sql as askClose } from './0011_ask_close.ts';
import { sql as planOptions } from './0012_plan_options.ts';
import { sql as taskNoRepo } from './0013_task_no_repo.ts';
import { sql as plansComments } from './0014_plans_comments.ts';
import { sql as runCostBase } from './0015_run_cost_base.ts';
import { sql as runPurpose } from './0016_run_purpose.ts';

export interface Migration {
  version: number;
  name: string;
  sql: string;
}

/** Append only. Never edit a migration that has shipped: add the next one. */
export const MIGRATIONS: readonly Migration[] = [
  { version: 1, name: 'init', sql: init },
  { version: 2, name: 'cleanup_jobs', sql: cleanupJobs },
  { version: 3, name: 'ask_request_id', sql: askRequestId },
  { version: 4, name: 'worktrees', sql: worktrees },
  { version: 5, name: 'captain_messages', sql: captainMessages },
  { version: 6, name: 'sources', sql: sources },
  { version: 7, name: 'checkpoints', sql: checkpoints },
  { version: 8, name: 'verdicts', sql: verdicts },
  { version: 9, name: 'task_commits', sql: taskCommits },
  { version: 10, name: 'task_repo', sql: taskRepo },
  { version: 11, name: 'ask_close', sql: askClose },
  { version: 12, name: 'plan_options', sql: planOptions },
  { version: 13, name: 'task_no_repo', sql: taskNoRepo },
  { version: 14, name: 'plans_comments', sql: plansComments },
  { version: 15, name: 'run_cost_base', sql: runCostBase },
  { version: 16, name: 'run_purpose', sql: runPurpose },
];
