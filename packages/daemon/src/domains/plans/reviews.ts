import type { Core, Ctx } from '@captain/core';
import {
  isLive,
  shortId,
  type Ask,
  type Event,
  type TaskId,
  type TaskNode,
} from '@captain/protocol';
import type { Bus } from '../../bus.ts';
import { errorFields, type Logger } from '../../log.ts';

export interface PlanReviewsDeps {
  core(): Core;
  bus: Bus;
  log: Logger;
  /** The user's note on a plan they sent back reaches Captain, who drafted it. */
  tellCaptain(text: string): Promise<void>;
  now(): string;
  /** Wait this long after the last task change before filing a review, so a tree built call by call is filed once, whole. */
  settleMs: number;
}

/** Answer written on a review closed because its plan was approved (by anyone, any client). */
export const APPROVED = 'approved';

/**
 * Needs-you `plan_review` items (§5.4) for draft trees: Captain's drafts (a complex top-level task,
 * or its split of an approved one, #120) wait for the user's plan.approve on the root, so they must
 * show up where the user looks, not only in chat.
 *
 * The rule is stateless, so a restart or a missed event changes nothing: a tree waiting for approval
 * (see draftRoots) has one open review, unless its last review was closed (sent back, or dismissed) after the last
 * change anywhere in its subtree. Approving its drafts, cancelling or archiving the root closes its review.
 * Answering a review instead of approving it is "send back": the note goes to Captain, the tree stays a
 * draft, and Captain's next change to it files a fresh review.
 */
export class PlanReviews {
  private readonly d: PlanReviewsDeps;
  private off: (() => void) | null = null;
  private timer: NodeJS.Timeout | null = null;

  constructor(deps: PlanReviewsDeps) {
    this.d = deps;
  }

  start(): void {
    if (this.off !== null) return;
    this.off = this.d.bus.on('core.events', (events) => {
      this.forwardSentBack(events);
      if (!events.some((e) => e.entity === 'task')) return;
      // Closing is immediate (an approved plan must leave Needs you at once); filing waits for the tree to settle.
      this.closeStale();
      this.poke();
    });
    this.closeStale();
    this.fileMissing();
  }

  stop(): void {
    this.off?.();
    this.off = null;
    if (this.timer !== null) clearTimeout(this.timer);
    this.timer = null;
  }

  private poke(): void {
    if (this.timer !== null) clearTimeout(this.timer);
    this.timer = setTimeout(() => {
      this.timer = null;
      if (this.off !== null) this.fileMissing();
    }, this.d.settleMs);
  }

  /**
   * Trees waiting for the user's plan approval, with the latest change anywhere in them: live
   * top-level trees holding a live draft node (a draft root, or Captain's draft split of an approved
   * task), unless a live leader runs the tree: drafts under it are the leader's to approve.
   */
  private draftRoots(): Map<TaskId, { root: TaskNode; changedAt: string }> {
    const core = this.d.core();
    const nodes = core.query.tasks.nodes();
    const led = new Set(
      core.query.runs
        .active()
        .filter((r) => r.role === 'leader' && isLive(r.state))
        .map((r) => r.taskId),
    );
    const out = new Map<TaskId, { root: TaskNode; changedAt: string }>();
    const changed = new Map<TaskId, string>();
    for (const n of nodes.values()) {
      const top = topOf(nodes, n);
      if (top === null) continue;
      if (n.updatedAt > (changed.get(top) ?? '')) changed.set(top, n.updatedAt);
      const root = nodes.get(top);
      if (root === undefined || !isLiveNode(root) || led.has(root.id) || out.has(top)) continue;
      if (n.phase === 'draft' && isLiveNode(n)) out.set(top, { root, changedAt: '' });
    }
    for (const [id, entry] of out) entry.changedAt = changed.get(id) ?? entry.root.updatedAt;
    return out;
  }

  private reviewsOf(taskId: TaskId): Ask[] {
    return this.d
      .core()
      .query.asks.list({ taskId, limit: 200 })
      .items.filter((a) => a.kind === 'plan_review');
  }

  private fileMissing(): void {
    try {
      for (const { root, changedAt } of this.draftRoots().values()) {
        const reviews = this.reviewsOf(root.id);
        if (reviews.some((a) => a.state === 'open')) continue;
        const lastClosed = reviews
          .map((a) => a.answeredAt ?? a.createdAt)
          .reduce<string | null>((m, t) => (m === null || t > m ? t : m), null);
        if (lastClosed !== null && lastClosed > changedAt) continue;
        const out = this.d
          .core()
          .cmd.asks.create(
            { actor: 'system', now: this.d.now() },
            { kind: 'plan_review', routeTo: 'user', taskId: root.id, body: reviewBody(root) },
          );
        this.d.bus.emit('core.events', out.events);
      }
    } catch (err) {
      this.d.log.warn('could not file plan reviews', errorFields(err));
    }
  }

  /** Reviews whose plan is no longer a live draft: approved → answered, otherwise dismissed. */
  private closeStale(): void {
    const core = this.d.core();
    try {
      const open = core.query.asks
        .list({ state: 'open', limit: 500 })
        .items.filter((a) => a.kind === 'plan_review');
      if (open.length === 0) return;
      const drafts = this.draftRoots();
      for (const ask of open) {
        if (ask.taskId !== null && drafts.has(ask.taskId)) continue;
        const task = ask.taskId === null ? null : core.query.tasks.nodes().get(ask.taskId);
        const ctx: Ctx = { actor: 'system', now: this.d.now() };
        const out =
          task?.phase === 'approved' && task.intent !== 'cancelled' && task.archivedAt === null
            ? core.cmd.asks.answer(ctx, { id: ask.id, text: APPROVED })
            : core.cmd.asks.dismiss(ctx, { id: ask.id, reason: 'the plan is no longer a draft' });
        this.d.bus.emit('core.events', out.events);
      }
    } catch (err) {
      this.d.log.warn('could not close plan reviews', errorFields(err));
    }
  }

  /** An answered review whose tree is still a draft was sent back: Captain gets the note. */
  private forwardSentBack(events: readonly Event[]): void {
    for (const e of events) {
      if (e.type !== 'ask.answered') continue;
      let ask: Ask;
      try {
        ask = this.d.core().query.asks.get(e.entityId).ask;
      } catch {
        continue;
      }
      if (ask.kind !== 'plan_review' || ask.taskId === null || ask.answer === null) continue;
      const root = this.d.core().query.tasks.nodes().get(ask.taskId);
      if (root === undefined || !this.draftRoots().has(root.id)) continue;
      const text = [
        `[plan sent back] The user did not approve the plan "${root.title}" (${shortId(root.id)}). Their note:`,
        ask.answer,
        '',
        `Revise the draft tree (capi task set / task new / task move / task block); it stays a draft. ` +
          `Your next change files a fresh review in their Needs you. Do not approve it yourself.`,
      ].join('\n');
      this.d.tellCaptain(text).catch((err: unknown) => {
        this.d.log.warn('could not tell Captain about a sent-back plan', {
          ask: ask.id,
          ...errorFields(err),
        });
      });
    }
  }
}

function isLiveNode(n: TaskNode): boolean {
  return n.archivedAt === null && n.intent !== 'cancelled';
}

function topOf(nodes: ReadonlyMap<TaskId, TaskNode>, n: TaskNode): TaskId | null {
  let cur: TaskNode | undefined = n;
  const seen = new Set<TaskId>();
  while (cur !== undefined && cur.parentId !== null) {
    if (seen.has(cur.id)) return null;
    seen.add(cur.id);
    cur = nodes.get(cur.parentId);
  }
  return cur?.id ?? null;
}

function reviewBody(root: TaskNode): string {
  const id = shortId(root.id);
  return [
    `Plan draft "${root.title}" waits for your review.`,
    `Approve: capi plan approve ${id} --expect-version <version> (TUI: y). ` +
      `Send it back to Captain with a note: capi ask answer <this ask> --text "..." (TUI: n).`,
  ].join('\n');
}
