import type { Core } from '@captain/core';
import {
  isLive,
  shortId,
  type CommentThread,
  type Event,
  type Run,
  type RunId,
  TaskIdSchema,
} from '@captain/protocol';
import type { Bus } from '../../bus.ts';
import { errorFields, type Logger } from '../../log.ts';

export interface CommentRoutingDeps {
  core(): Core;
  bus: Bus;
  log: Logger;
  /** Captain drafted the plan: comments on drafts are its to act on. */
  tellCaptain(text: string): Promise<void>;
  /** A live agent on the commented task (or its leader) gets the comment as the person's words. */
  sendToRun(id: RunId, text: string): Promise<void>;
  leaderFor(taskId: string): Run | null;
  /** Quiet time before a batch goes out, so five comments in a row make one message. */
  batchMs?: number;
}

type Target = { kind: 'captain' } | { kind: 'run'; id: RunId };

/** One thing the person said: a new thread or a reply in one. */
interface Item {
  threadId: string;
  body: string;
  isReply: boolean;
}

const DEFAULT_BATCH_MS = 8000;

/**
 * Sends the person's plan comments to whoever can act on them (§5.5 route_to; design: to the
 * owner or leader, not always Captain). A draft task is Captain's (it drafted the plan); an
 * approved one goes to its live worker, else the nearest live leader, else Captain. Only the
 * person's comments are sent: agents' replies and a plan check's findings are for the person to read.
 *
 * Pending batches live in memory: a daemon restart drops at most one batch, which still shows in
 * the tree's open threads and is listed again when the plan is sent back.
 */
export class CommentRouting {
  private readonly d: CommentRoutingDeps;
  private off: (() => void) | null = null;
  private readonly pending = new Map<
    string,
    { target: Target; items: Item[]; timer: NodeJS.Timeout }
  >();

  constructor(deps: CommentRoutingDeps) {
    this.d = deps;
  }

  start(): void {
    if (this.off !== null) return;
    this.off = this.d.bus.on('core.events', (events) => {
      this.collect(events);
    });
  }

  stop(): void {
    this.off?.();
    this.off = null;
    for (const p of this.pending.values()) clearTimeout(p.timer);
    this.pending.clear();
  }

  /** Send every pending batch now (tests; and before a plan goes back to Captain). */
  async flush(): Promise<void> {
    const keys = [...this.pending.keys()];
    await Promise.all(keys.map((k) => this.send(k)));
  }

  private collect(events: readonly Event[]): void {
    for (const e of events) {
      if (e.actor !== 'user') continue;
      if (e.type !== 'comment.added' && e.type !== 'comment.replied') continue;
      const comment = e.payload['comment'];
      const body =
        typeof comment === 'object' && comment !== null && 'body' in comment
          ? String(comment.body)
          : '';
      const taskId = e.entityId;
      const threadId = typeof e.payload['threadId'] === 'string' ? e.payload['threadId'] : null;
      if (threadId === null) continue;
      try {
        const target = this.targetFor(taskId);
        const key = target.kind === 'captain' ? 'captain' : target.id;
        const item: Item = { threadId, body, isReply: e.type === 'comment.replied' };
        const cur = this.pending.get(key);
        if (cur !== undefined) clearTimeout(cur.timer);
        const timer = setTimeout(() => {
          // send() never rejects, but a timer must not be able to take the daemon down (Mac mini 12/17).
          this.send(key).catch((err: unknown) => {
            this.d.log.warn('could not send plan comments', errorFields(err));
          });
        }, this.d.batchMs ?? DEFAULT_BATCH_MS);
        timer.unref();
        this.pending.set(key, { target, items: [...(cur?.items ?? []), item], timer });
      } catch (err) {
        this.d.log.warn('could not route a comment', { thread: threadId, ...errorFields(err) });
      }
    }
  }

  private targetFor(taskId: string): Target {
    const core = this.d.core();
    const id = TaskIdSchema.safeParse(taskId);
    const node = id.success ? core.query.tasks.nodes().get(id.data) : undefined;
    if (node === undefined || node.phase === 'draft') return { kind: 'captain' };
    if (node.currentRunId !== null) {
      const run = core.query.runs.get({ id: node.currentRunId }).run;
      if (run.role === 'worker' && isLive(run.state)) return { kind: 'run', id: run.id };
    }
    const leader = this.d.leaderFor(taskId);
    return leader === null ? { kind: 'captain' } : { kind: 'run', id: leader.id };
  }

  private async send(key: string): Promise<void> {
    const batch = this.pending.get(key);
    if (batch === undefined) return;
    clearTimeout(batch.timer);
    this.pending.delete(key);
    try {
      const text = this.message(batch.items);
      if (text === null) return;
      await this.deliver(batch.target, key, text);
    } catch (err) {
      this.d.log.warn('could not build plan comments', { to: key, ...errorFields(err) });
    }
  }

  /**
   * A plan sent back lists its open threads itself: drop what is still waiting for Captain on that
   * tree, so the same comment does not arrive twice (Mac mini 12/17).
   */
  discardFor(rootId: string): void {
    const batch = this.pending.get('captain');
    if (batch === undefined) return;
    const core = this.d.core();
    batch.items = batch.items.filter(
      (it) => core.query.comments.get(it.threadId)?.rootId !== rootId,
    );
    if (batch.items.length === 0) {
      clearTimeout(batch.timer);
      this.pending.delete('captain');
    }
  }

  private async deliver(target: Target, key: string, text: string): Promise<void> {
    try {
      if (target.kind === 'captain') await this.d.tellCaptain(text);
      else await this.d.sendToRun(target.id, text);
    } catch (err) {
      this.d.log.warn('could not deliver plan comments', { to: key, ...errorFields(err) });
      // The run ended between comment and delivery: Captain picks it up instead of nobody.
      if (target.kind === 'run') {
        await this.d.tellCaptain(text).catch((e: unknown) => {
          this.d.log.warn('could not tell Captain about plan comments', errorFields(e));
        });
      }
    }
  }

  private message(items: readonly Item[]): string | null {
    const core = this.d.core();
    const threads = new Map<string, CommentThread>();
    const lines: string[] = [];
    for (const it of items) {
      // A thread's task may be deleted while the batch waits: the thread is still there, orphaned.
      const t = threads.get(it.threadId) ?? core.query.comments.get(it.threadId);
      if (t === null) continue;
      threads.set(it.threadId, t);
      const where = describe(core, t);
      const id = shortId(t.id);
      lines.push(
        '',
        it.isReply ? `• Reply in ${id} (${where}):` : `• New comment ${id} on ${where}:`,
        ...(t.quote === '' || it.isReply ? [] : [`  > ${t.quote.replace(/\n/g, '\n  > ')}`]),
        `  ${it.body.replace(/\n/g, '\n  ')}`,
      );
    }
    if (lines.length === 0) return null;
    return [
      `[plan comments] The user commented on the plan:`,
      ...lines,
      '',
      'Act on each: change the task or plan as asked (capi task set / task new / task move / plan prose), ' +
        'then answer in its thread with what you changed (capi comment reply <id> --body "...") and resolve it ' +
        '(capi comment resolve <id>). If you disagree or need more, reply and leave it open.',
    ].join('\n');
  }
}

function describe(core: Core, t: CommentThread): string {
  const node = core.query.tasks.nodes().get(t.taskId);
  const name =
    node === undefined
      ? `deleted task ${shortId(t.taskId)}`
      : `"${node.title}" (${shortId(t.taskId)})`;
  return t.field === 'node'
    ? name
    : `${name} · ${t.field === 'plan_prose' ? 'plan prose' : t.field}`;
}
