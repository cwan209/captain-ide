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
  /** Permission asks: the agent's request id, so the decision reaches the hook that waits on it. */
  requestId?: string | undefined;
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
    closedBy: null,
    closeReason: null,
  };
  insertAsk(db, ask, p.requestId);
  tx.emit({
    type: 'ask.created',
    entity: 'ask',
    entityId: ask.id,
    payload: { ask, ...(p.requestId === undefined ? {} : { requestId: p.requestId }) },
  });
  return { ask };
});

export const answer = command('ask.answer', (tx, p: { id: string; text: string }): { ask: Ask } => {
  const before = openAsk(tx, p.id);
  const after: Ask = { ...before, answer: p.text, state: 'answered', ...closed(tx) };
  write(tx, 'ask.answered', before, after);
  return { ask: after };
});

/** The user's allow/deny on a permission ask (§8.2). The answer text is what the agent is told. */
export const decide = command(
  'ask.decide',
  (
    tx,
    p: { id: string; decision: 'allow' | 'deny'; message?: string | undefined },
  ): { ask: Ask } => {
    const before = openAsk(tx, p.id);
    if (before.kind !== 'permission') {
      throw new CaptainError(
        'validation',
        `ask ${before.id} is a ${before.kind}, not a permission`,
        'answer it with ask.answer',
      );
    }
    const text =
      p.decision === 'allow'
        ? 'allow'
        : `deny${p.message === undefined || p.message === '' ? '' : `: ${p.message}`}`;
    const after: Ask = { ...before, answer: text, state: 'answered', ...closed(tx) };
    write(tx, 'ask.answered', before, after);
    return { ask: after };
  },
);

/** Hand an open ask to someone else (a leader escalating to the user, §5.4). */
export const route = command(
  'ask.route',
  (tx, p: { id: string; routeTo: RouteTo; reason?: string | undefined }): { ask: Ask } => {
    const before = openAsk(tx, p.id);
    const after: Ask = { ...before, routeTo: p.routeTo };
    write(tx, 'ask.routed', before, after, p.reason);
    return { ask: after };
  },
);

/** Every open ask routed to this target goes to someone else (its leader ended). */
export function rerouteOpen(tx: Tx, from: RouteTo, to: RouteTo, reason: string): number {
  const open = tx.db
    .prepare(`${ASK_SELECT} WHERE state = 'open' AND route_to = ? ORDER BY id`)
    .all(from)
    .map(askFromRow);
  for (const before of open) write(tx, 'ask.routed', before, { ...before, routeTo: to }, reason);
  return open.length;
}

export const reroute = command(
  'ask.reroute',
  (tx, p: { from: RouteTo; to: RouteTo; reason: string }): { rerouted: number } => ({
    rerouted: rerouteOpen(tx, p.from, p.to, p.reason),
  }),
);

export const dismiss = command(
  'ask.dismiss',
  (tx, p: { id: string; reason?: string | undefined }): { ask: Ask } => {
    const before = openAsk(tx, p.id);
    const after: Ask = { ...before, state: 'dismissed', ...closed(tx, p.reason) };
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
      { ...before, state: 'dismissed', ...closed(tx, reason) },
      reason,
    );
  }
  return open.length;
}

function closed(tx: Tx, reason?: string): Pick<Ask, 'answeredAt' | 'closedBy' | 'closeReason'> {
  return { answeredAt: tx.ctx.now, closedBy: tx.ctx.actor, closeReason: reason ?? null };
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
  type: 'ask.answered' | 'ask.dismissed' | 'ask.routed',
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
