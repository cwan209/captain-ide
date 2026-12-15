import {
  AskSchema,
  CaptainError,
  type Ask,
  type AskKind,
  type RouteTo,
  type TaskId,
} from '@captain/protocol';
import { diff, resolveId } from '../../sql.ts';
import { command, type Tx } from '../../tx.ts';
import { askFromRow, ASK_SELECT, insertAsk, loadAsk, writeAsk } from './rows.ts';

export interface CreateAskParams {
  body: string;
  taskId?: string | undefined;
  runId?: string | undefined;
  kind?: AskKind;
  /** Routing (a worker's question goes to its leader first) is decided by the daemon, which knows roles. */
  routeTo?: RouteTo | undefined;
}

export const create = command('ask.create', (tx, p: CreateAskParams): { ask: Ask } => {
  const { db, ctx } = tx;
  const ask: Ask = {
    id: AskSchema.shape.id.parse(tx.newId('ask')),
    taskId:
      p.taskId === undefined ? null : AskSchema.shape.taskId.parse(resolveId(db, 'task', p.taskId)),
    runId:
      p.runId === undefined ? null : AskSchema.shape.runId.parse(resolveId(db, 'run', p.runId)),
    kind: p.kind ?? 'question',
    routeTo: p.routeTo ?? 'user',
    author: ctx.actor,
    body: p.body,
    answer: null,
    decisionWikiId: null,
    state: 'open',
    createdAt: ctx.now,
    answeredAt: null,
  };
  insertAsk(db, ask);
  tx.emit({ type: 'ask.created', entity: 'ask', entityId: ask.id, payload: { ask } });
  return { ask };
});

export const answer = command('ask.answer', (tx, p: { id: string; text: string }): { ask: Ask } => {
  const before = openAsk(tx, p.id);
  const after: Ask = { ...before, answer: p.text, state: 'answered', answeredAt: tx.ctx.now };
  write(tx, 'ask.answered', before, after);
  return { ask: after };
});

export const dismiss = command(
  'ask.dismiss',
  (tx, p: { id: string; reason?: string | undefined }): { ask: Ask } => {
    const before = openAsk(tx, p.id);
    const after: Ask = { ...before, state: 'dismissed', answeredAt: tx.ctx.now };
    write(tx, 'ask.dismissed', before, after, p.reason);
    return { ask: after };
  },
);

/** Close every open ask on these tasks (archiving a subtree, §5.9). Runs inside the caller's command. */
export function dismissOpenAsks(tx: Tx, taskIds: readonly TaskId[], reason: string): number {
  if (taskIds.length === 0) return 0;
  const open = tx.db
    .prepare(
      `${ASK_SELECT} WHERE state = 'open' AND task_id IN (${taskIds.map(() => '?').join(', ')}) ORDER BY id`,
    )
    .all(...taskIds)
    .map(askFromRow);
  for (const before of open) {
    write(
      tx,
      'ask.dismissed',
      before,
      { ...before, state: 'dismissed', answeredAt: tx.ctx.now },
      reason,
    );
  }
  return open.length;
}

function openAsk(tx: Tx, ref: string): Ask {
  const ask = loadAsk(tx.db, resolveId(tx.db, 'ask', ref));
  if (ask.state !== 'open') {
    throw new CaptainError('conflict', `ask ${ask.id} is already ${ask.state}`, undefined, { ask });
  }
  return ask;
}

function write(
  tx: Tx,
  type: 'ask.answered' | 'ask.dismissed',
  before: Ask,
  after: Ask,
  reason?: string,
): void {
  const d = diff(before, after);
  if (d === null) return;
  writeAsk(tx.db, before.id, d.after);
  tx.emit({
    type,
    entity: 'ask',
    entityId: before.id,
    payload: { ...d, ...(reason === undefined ? {} : { reason }) },
  });
}
