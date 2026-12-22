import {
  CommentFieldSchema,
  CommentSchema,
  CommentThreadSchema,
  type Comment,
  type CommentField,
  type CommentThread,
  type TaskId,
} from '@captain/protocol';
import type { Db } from '../../db/types.ts';
import { asRecord, fromRow } from '../../sql.ts';
import { findTask } from '../tasks/rows.ts';
import { locate } from './anchor.ts';

export const THREAD_COLUMNS: ReadonlySet<string> = new Set([
  'id',
  'task_id',
  'root_id',
  'field',
  'quote',
  'prefix',
  'suffix',
  'state',
  'label',
  'created_at',
  'updated_at',
]);

export const COMMENT_COLUMNS: ReadonlySet<string> = new Set([
  'id',
  'thread_id',
  'author',
  'body',
  'created_at',
]);

/** The stored half of a thread: what is written, before its state is read against the text. */
export interface ThreadRow {
  id: string;
  taskId: string;
  rootId: string;
  field: CommentField;
  quote: string;
  prefix: string;
  suffix: string;
  state: 'open' | 'resolved';
  label: string | null;
  createdAt: string;
  updatedAt: string;
}

const SELECT_THREAD = `SELECT ${[...THREAD_COLUMNS].join(', ')} FROM comment_threads`;

function rowOf(raw: unknown): ThreadRow {
  const r = fromRow(raw);
  return {
    id: String(r['id']),
    taskId: String(r['taskId']),
    rootId: String(r['rootId']),
    field: CommentFieldSchema.parse(r['field']),
    quote: String(r['quote']),
    prefix: String(r['prefix']),
    suffix: String(r['suffix']),
    state: r['state'] === 'resolved' ? 'resolved' : 'open',
    label: typeof r['label'] === 'string' ? r['label'] : null,
    createdAt: String(r['createdAt']),
    updatedAt: String(r['updatedAt']),
  };
}

export function findThreadRow(db: Db, id: string): ThreadRow | null {
  const raw: unknown = db.prepare(`${SELECT_THREAD} WHERE id = ?`).get(id);
  return raw === undefined ? null : rowOf(raw);
}

export function threadRows(db: Db, where: string, params: Record<string, unknown>): ThreadRow[] {
  return db
    .prepare(`${SELECT_THREAD} WHERE ${where} ORDER BY created_at, id`)
    .all(params)
    .map(rowOf);
}

function commentsOf(db: Db, threadId: string): Comment[] {
  return db
    .prepare('SELECT * FROM comments WHERE thread_id = ? ORDER BY created_at, id')
    .all(threadId)
    .map((raw) => CommentSchema.parse(fromRow(raw)));
}

/**
 * The current text of what a thread is on; null when its task is gone or archived (an orphan).
 * Plan prose that was never written reads as empty.
 */
export function fieldText(db: Db, taskId: string, field: CommentField): string | null {
  const task = findTask(db, taskId);
  if (task?.archivedAt !== null) return null;
  switch (field) {
    case 'title':
      return task.title;
    case 'brief':
      return task.brief;
    case 'acceptance':
      return task.acceptance;
    case 'node':
      return '';
    case 'plan_prose': {
      const prose: unknown = db
        .prepare('SELECT prose FROM plans WHERE task_id = ?')
        .pluck()
        .get(taskId);
      return typeof prose === 'string' ? prose : '';
    }
  }
}

/** A stored thread read against the text as it is now: anchor found, or orphaned. */
export function threadOf(db: Db, row: ThreadRow): CommentThread {
  const text = fieldText(db, row.taskId, row.field);
  const anchor =
    text === null || row.field === 'node' ? null : locate(text, row.quote, row.prefix, row.suffix);
  const lost = text === null || (row.field !== 'node' && anchor === null);
  return CommentThreadSchema.parse({
    ...row,
    state: row.state === 'open' && lost ? 'orphaned' : row.state,
    anchor,
    comments: commentsOf(db, row.id),
  });
}

/** The top of a task's tree. */
export function rootOf(db: Db, taskId: TaskId): TaskId {
  let cur = findTask(db, taskId);
  const seen = new Set<string>();
  while (cur !== null && cur.parentId !== null && !seen.has(cur.id)) {
    seen.add(cur.id);
    const parent = findTask(db, cur.parentId);
    if (parent === null) break;
    cur = parent;
  }
  return cur?.id ?? taskId;
}

export function taskOfThread(db: Db, id: string): string | null {
  const raw: unknown = db.prepare('SELECT task_id FROM comment_threads WHERE id = ?').get(id);
  return raw === undefined ? null : String(asRecord(raw)['task_id']);
}
