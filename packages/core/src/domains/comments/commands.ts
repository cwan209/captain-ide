import {
  CaptainError,
  CommentSchema,
  type Comment,
  type CommentField,
  type CommentThread,
} from '@captain/protocol';
import { insertRow, resolveId, toColumns } from '../../sql.ts';
import { command, type Tx } from '../../tx.ts';
import { loadTask } from '../tasks/rows.ts';
import { contextAt, locate, occurrences } from './anchor.ts';
import {
  COMMENT_COLUMNS,
  THREAD_COLUMNS,
  fieldText,
  findThreadRow,
  rootOf,
  threadOf,
  type ThreadRow,
} from './rows.ts';

export interface AddCommentParams {
  taskId: string;
  field: CommentField;
  quote?: string | undefined;
  prefix?: string | undefined;
  suffix?: string | undefined;
  body: string;
  label?: string | undefined;
}

/**
 * Open a thread (§5.5). The author is the caller (ctx.actor): people, Captain, agents, or the
 * daemon on behalf of a plan check. The quote must be in the field now; a quote that appears more
 * than once needs prefix or suffix to say which.
 */
export const add = command('comment.add', (tx, p: AddCommentParams): { thread: CommentThread } => {
  const { db, ctx } = tx;
  const task = loadTask(db, resolveId(db, 'task', p.taskId));
  if (task.archivedAt !== null) {
    throw new CaptainError('validation', `task ${task.id} is archived`, 'restore it first');
  }
  let quote = '';
  let prefix = '';
  let suffix = '';
  if (p.field !== 'node') {
    quote = p.quote ?? '';
    if (quote === '') {
      throw new CaptainError(
        'validation',
        `a comment on ${p.field} quotes the text it is about`,
        'pass --quote, or use --field node',
      );
    }
    const text = fieldText(db, task.id, p.field) ?? '';
    const given = (p.prefix ?? '') !== '' || (p.suffix ?? '') !== '';
    if (!given && occurrences(text, quote).length > 1) {
      throw new CaptainError(
        'validation',
        `"${quote}" appears more than once in the ${p.field}`,
        'pass --prefix or --suffix (text just before or after it) to say which',
      );
    }
    const anchor = locate(text, quote, p.prefix ?? '', p.suffix ?? '');
    if (anchor === null) {
      throw new CaptainError(
        'validation',
        `"${quote}" is not in the task's ${p.field}`,
        'quote the text as it is now (capi plan show)',
      );
    }
    quote = text.slice(anchor.start, anchor.end);
    ({ prefix, suffix } = contextAt(text, anchor));
  }
  const row: ThreadRow = {
    id: tx.newId('commentThread'),
    taskId: task.id,
    rootId: rootOf(db, task.id),
    field: p.field,
    quote,
    prefix,
    suffix,
    state: 'open',
    label: p.label ?? null,
    createdAt: ctx.now,
    updatedAt: ctx.now,
  };
  insertRow(db, 'comment_threads', toColumns(row, THREAD_COLUMNS));
  const comment = insertComment(tx, row.id, p.body);
  const thread = threadOf(db, row);
  tx.emit({
    type: 'comment.added',
    entity: 'comment',
    entityId: row.id,
    payload: { taskId: row.taskId, thread: row, comment },
  });
  return { thread };
});

export const reply = command(
  'comment.reply',
  (tx, p: { threadId: string; body: string }): { comment: Comment; thread: CommentThread } => {
    const row = loadThread(tx, p.threadId);
    const comment = insertComment(tx, row.id, p.body);
    touch(tx, row.id);
    tx.emit({
      type: 'comment.replied',
      entity: 'comment',
      entityId: row.id,
      payload: { taskId: row.taskId, comment },
    });
    return { comment, thread: threadOf(tx.db, { ...row, updatedAt: tx.ctx.now }) };
  },
);

export const resolve = command(
  'comment.resolve',
  (tx, p: { threadId: string }): { thread: CommentThread } => setState(tx, p.threadId, 'resolved'),
);

export const reopen = command(
  'comment.reopen',
  (tx, p: { threadId: string }): { thread: CommentThread } => setState(tx, p.threadId, 'open'),
);

function setState(tx: Tx, ref: string, state: 'open' | 'resolved'): { thread: CommentThread } {
  const row = loadThread(tx, ref);
  // Asking for the state it is in already is a no-op, not an error: two people may click at once.
  if (row.state === state) return { thread: threadOf(tx.db, row) };
  tx.db
    .prepare('UPDATE comment_threads SET state = ?, updated_at = ? WHERE id = ?')
    .run(state, tx.ctx.now, row.id);
  tx.emit({
    type: state === 'resolved' ? 'comment.resolved' : 'comment.reopened',
    entity: 'comment',
    entityId: row.id,
    payload: { taskId: row.taskId, state, updatedAt: tx.ctx.now },
  });
  return { thread: threadOf(tx.db, { ...row, state, updatedAt: tx.ctx.now }) };
}

function loadThread(tx: Tx, ref: string): ThreadRow {
  const id = resolveId(tx.db, 'commentThread', ref);
  const row = findThreadRow(tx.db, id);
  if (row === null) throw new CaptainError('not_found', `no comment thread ${ref}`);
  return row;
}

function touch(tx: Tx, threadId: string): void {
  tx.db.prepare('UPDATE comment_threads SET updated_at = ? WHERE id = ?').run(tx.ctx.now, threadId);
}

function insertComment(tx: Tx, threadId: string, body: string): Comment {
  const comment = CommentSchema.parse({
    id: tx.newId('comment'),
    threadId,
    author: tx.ctx.actor,
    body,
    createdAt: tx.ctx.now,
  });
  insertRow(tx.db, 'comments', toColumns(comment, COMMENT_COLUMNS));
  return comment;
}
