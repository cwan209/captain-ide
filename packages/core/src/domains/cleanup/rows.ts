import { CaptainError, CleanupJobIdSchema, type CleanupJobId } from '@captain/protocol';
import type { Db } from '../../db/types.ts';
import { asRecord } from '../../sql.ts';

export interface CleanupItem {
  kind: 'file' | 'dir' | 'worktree' | 'branch';
  /** Path for file/dir/worktree, branch name for branch. */
  target: string;
  done: boolean;
  error?: string;
}

export type CleanupState = 'pending' | 'done' | 'needs_attention';

export interface CleanupJob {
  id: CleanupJobId;
  createdAt: string;
  items: CleanupItem[];
  state: CleanupState;
}

const KINDS = new Set(['file', 'dir', 'worktree', 'branch']);
const STATES = new Set(['pending', 'done', 'needs_attention']);

function parseItems(text: unknown): CleanupItem[] {
  if (typeof text !== 'string') throw new Error('cleanup_jobs.items is not text');
  const raw: unknown = JSON.parse(text);
  if (!Array.isArray(raw)) throw new Error('cleanup_jobs.items is not a list');
  return raw.map((x) => {
    const o = asRecord(x);
    const kind = o['kind'];
    const target = o['target'];
    const err = o['error'];
    if (typeof kind !== 'string' || !KINDS.has(kind) || typeof target !== 'string') {
      throw new Error('bad cleanup item');
    }
    return {
      kind: kind as CleanupItem['kind'],
      target,
      done: o['done'] === true,
      ...(typeof err === 'string' ? { error: err } : {}),
    };
  });
}

export function jobFromRow(row: unknown): CleanupJob {
  const r = asRecord(row);
  const state = r['state'];
  const createdAt = r['created_at'];
  if (typeof state !== 'string' || !STATES.has(state) || typeof createdAt !== 'string') {
    throw new Error('bad cleanup_jobs row');
  }
  return {
    id: CleanupJobIdSchema.parse(r['id']),
    createdAt,
    items: parseItems(r['items']),
    state: state as CleanupState,
  };
}

export function loadJob(db: Db, id: string): CleanupJob {
  const row: unknown = db.prepare('SELECT * FROM cleanup_jobs WHERE id = ?').get(id);
  if (row === undefined) throw new CaptainError('not_found', `no cleanup job ${id}`);
  return jobFromRow(row);
}

export function pendingJobs(db: Db): CleanupJob[] {
  return db
    .prepare("SELECT * FROM cleanup_jobs WHERE state = 'pending' ORDER BY id")
    .all()
    .map(jobFromRow);
}

export function insertJob(db: Db, job: CleanupJob): void {
  db.prepare('INSERT INTO cleanup_jobs (id, created_at, items, state) VALUES (?, ?, ?, ?)').run(
    job.id,
    job.createdAt,
    JSON.stringify(job.items),
    job.state,
  );
}
