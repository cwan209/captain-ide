import type { Core } from '@captain/core';
import { CaptainError, type TaskId } from '@captain/protocol';
import type { Bus } from '../../bus.ts';

/** Every ask this module raises starts so: how it finds its own asks again. */
const LEAD = 'Captain could not start';

export interface StuckDeps {
  core: Core;
  bus: Bus;
  now: string;
}

/**
 * Tell the person a task could not start, once. The scheduler forgets its failures when the daemon
 * restarts and tries again; without this check every restart added another copy of the same ask
 * (Luke's install, 12/17: 9 asks after 3 restarts).
 */
export function raiseStartFailure(
  d: StuckDeps,
  task: { id: TaskId; title: string },
  what: string,
  err: unknown,
): void {
  const open = d.core.query.asks
    .list({ taskId: task.id, state: 'open', limit: 200 })
    .items.some((a) => a.kind === 'stuck' && a.body.startsWith(LEAD));
  if (open) return;
  const message = err instanceof Error ? err.message : String(err);
  // The hint is how to fix it (`capi task set … --repo …`); the ask is where the person reads it.
  const hint = err instanceof CaptainError && err.hint !== undefined ? ` Fix: ${err.hint}.` : '';
  const out = d.core.cmd.asks.create(
    { actor: 'system', now: d.now },
    {
      kind: 'stuck',
      routeTo: 'user',
      taskId: task.id,
      body: `${LEAD} ${what === '' ? '' : `${what} `}"${task.title}": ${message}.${hint} Fix it and change the task (or start it by hand); Captain tries again only then, or after a daemon restart.`,
    },
  );
  d.bus.emit('core.events', out.events);
}

/** It started after all (fixed, or a restart retried it): its old start-failure ask is moot. */
export function clearStartFailure(d: StuckDeps, taskId: TaskId): void {
  const { items } = d.core.query.asks.list({ taskId, state: 'open', limit: 200 });
  for (const a of items) {
    if (a.kind !== 'stuck' || !a.body.startsWith(LEAD)) continue;
    const out = d.core.cmd.asks.dismiss(
      { actor: 'system', now: d.now },
      { id: a.id, reason: 'started' },
    );
    d.bus.emit('core.events', out.events);
  }
}
