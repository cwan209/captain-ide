import type { Core, Ctx } from '@captain/core';
import {
  CaptainError,
  PLAN_REVIEW_SEND_BACK,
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
  /** A daemon note for Captain (not the person's words): its plan was approved. */
  noteCaptain?(text: string): Promise<void>;
  /** The plan went back with its open comments listed: comments still waiting to be sent are dropped. */
  onSentBack?(rootId: TaskId): void;
  now(): string;
}

/** Answer written on a review closed because its plan was approved (by anyone, any client). */
export const APPROVED = 'approved';

/**
 * Needs-you `plan_review` items (§5.4) for draft trees: Captain's drafts (a complex top-level task,
 * or its split of an approved one, #120) wait for the user's plan.approve on the root, so they must
 * show up where the user looks, not only in chat.
 *
 * A review is filed when Captain says the plan is ready (`plan.submit`), not when the tree goes quiet:
 * a timer filed reviews of half-built trees mid-edit (Mac mini 12/17), which y could then approve
 * (Luke 12/17: Captain says it is done, then the review opens). As a net for a Captain that forgets,
 * the end of each Captain turn files reviews for trees changed since their last review closed.
 * Approving its drafts, cancelling or archiving the root closes its review. Answering a review instead
 * of approving it is "send back": the note goes to Captain, the tree stays a draft until it submits again.
 */
export class PlanReviews {
  private readonly d: PlanReviewsDeps;
  private off: (() => void)[] = [];

  constructor(deps: PlanReviewsDeps) {
    this.d = deps;
  }

  start(): void {
    if (this.off.length > 0) return;
    this.off.push(
      this.d.bus.on('core.events', (events) => {
        this.forwardSentBack(events);
        if (events.some((e) => e.entity === 'task')) this.closeStale();
        this.closeApprovalQuestions(events);
      }),
      this.d.bus.on('run.changed', (run) => {
        if (run.role === 'captain' && run.state === 'idle') this.fileMissing();
      }),
    );
    this.closeStale();
  }

  stop(): void {
    for (const off of this.off) off();
    this.off = [];
  }

  /** `plan.submit`: the tree holding `ref` is ready; its open review (filed now if none). */
  submit(ref: string, note: string | undefined, actor: Ctx['actor']): { ask: Ask } {
    const core = this.d.core();
    const nodes = core.query.tasks.nodes();
    const { task } = core.query.tasks.get({ id: ref });
    const node = nodes.get(task.id);
    const top = node === undefined ? null : topOf(nodes, node);
    const tree = top === null ? undefined : this.draftRoots().get(top);
    if (tree === undefined) {
      throw new CaptainError(
        'validation',
        `no draft plan to review under ${shortId(task.id)}: its tree has no live draft task, or a leader runs it`,
        'create the subtasks without --phase (drafts), then submit the top-level task',
      );
    }
    const open = this.reviewsOf(tree.root.id).find((a) => a.state === 'open');
    const body = reviewBody(tree.root, note, this.draftedByPerson(tree.root.id));
    if (open !== undefined) {
      if (open.body === body || note === undefined) return { ask: open };
      // A resubmission with a new note replaces the open review, so the card shows what changed
      // (Mac mini 12/17: the old note stayed up after Captain revised and submitted again).
      const out = core.cmd.asks.dismiss(
        { actor, now: this.d.now() },
        { id: open.id, reason: 'replaced by a newer submission' },
      );
      this.d.bus.emit('core.events', out.events);
    }
    const out = core.cmd.asks.create(
      { actor, now: this.d.now() },
      {
        kind: 'plan_review',
        routeTo: 'user',
        taskId: tree.root.id,
        body,
      },
    );
    this.d.bus.emit('core.events', out.events);
    return out.result;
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

  /**
   * `taskId` is in a draft tree waiting for the person's approval that Captain drafted: findings on
   * it are Captain's to act on, not the person's own split (#172 follow-up).
   */
  captainDraft(taskId: TaskId): boolean {
    const nodes = this.d.core().query.tasks.nodes();
    const node = nodes.get(taskId);
    const top = node === undefined ? null : topOf(nodes, node);
    if (top === null || !this.draftRoots().has(top)) return false;
    return !this.draftedByPerson(top);
  }

  private reviewsOf(taskId: TaskId): Ask[] {
    return this.d
      .core()
      .query.asks.list({ taskId, limit: 200 })
      .items.filter((a) => a.kind === 'plan_review');
  }

  /**
   * Every live draft node in the tree was created by the person (TUI or `capi` as the user), so
   * Captain has no part in it: nothing to send back to it (Mac mini 12/17).
   */
  private draftedByPerson(rootId: TaskId): boolean {
    const core = this.d.core();
    const { nodes } = core.query.tasks.tree({ rootId });
    const drafts = nodes.filter((n) => n.phase === 'draft' && isLiveNode(n));
    return (
      drafts.length > 0 &&
      drafts.every((n) =>
        core.query.tasks
          .history({ id: n.id, limit: 500 })
          .items.some((i) => i.type === 'task.created' && i.actor === 'user'),
      )
    );
  }

  private fileMissing(): void {
    try {
      for (const { root, changedAt } of this.draftRoots().values()) {
        // The net is for Captain's plans; a person's own draft is reviewed when they submit it.
        if (this.draftedByPerson(root.id)) continue;
        const reviews = this.reviewsOf(root.id);
        if (reviews.some((a) => a.state === 'open')) continue;
        const lastClosed = reviews
          .map((a) => a.answeredAt ?? a.createdAt)
          .reduce<string | null>((m, t) => (m === null || t > m ? t : m), null);
        if (lastClosed !== null && lastClosed > changedAt) continue;
        const out = this.d.core().cmd.asks.create(
          { actor: 'system', now: this.d.now() },
          {
            kind: 'plan_review',
            routeTo: 'user',
            taskId: root.id,
            body: reviewBody(root, undefined, false),
          },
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
        const approved =
          task?.phase === 'approved' && task.intent !== 'cancelled' && task.archivedAt === null;
        const out = approved
          ? core.cmd.asks.answer(ctx, { id: ask.id, text: APPROVED })
          : core.cmd.asks.dismiss(ctx, { id: ask.id, reason: 'the plan is no longer a draft' });
        this.d.bus.emit('core.events', out.events);
        // Without this Captain learns of the approval only by asking (Mac mini 12/17).
        if (approved) {
          this.d
            .noteCaptain?.(
              `The plan "${task.title}" (${shortId(task.id)}) was approved. The scheduler and its leader start the work; do not start runs in it yourself. You hear from it again when the whole tree is done or blocked, a run fails, or a question is routed to you. No reply needed.`,
            )
            .catch((err: unknown) => {
              this.d.log.warn('could not tell Captain a plan was approved', errorFields(err));
            });
        }
      }
    } catch (err) {
      this.d.log.warn('could not close plan reviews', errorFields(err));
    }
  }

  /**
   * A leader asks the person to approve drafts below its task with a plain question (it cannot
   * approve them itself): once the person approves them, that question is answered, or it sat in
   * Needs you after the fact (Mac mini 12/17). Matched by wording, on the approved draft or a task
   * above it, so its other questions stay open.
   */
  private closeApprovalQuestions(events: readonly Event[]): void {
    const approvals = events.filter(
      (e) =>
        e.type === 'task.updated' &&
        (e.payload['before'] as { phase?: unknown } | undefined)?.phase === 'draft' &&
        (e.payload['after'] as { phase?: unknown } | undefined)?.phase === 'approved',
    );
    const approved = approvals.map((e) => e.entityId);
    // Say who approved: a leader approving its own new subtask is not the person (Mac mini 12/17).
    const byPerson = approvals.some((e) => e.actor === 'user');
    const by = byPerson
      ? 'the person approved this plan'
      : `approved by ${approvals[0]?.actor.startsWith('run:') === true ? `run ${shortId(approvals[0].actor.slice(4))}` : (approvals[0]?.actor ?? 'someone')}, not by the person`;
    if (approved.length === 0) return;
    const core = this.d.core();
    try {
      const nodes = core.query.tasks.nodes();
      // The question sits on an approved draft or on any task above one.
      const near = new Set<string>();
      for (const id of approved) {
        let n = nodes.get(id as TaskId);
        while (n !== undefined) {
          near.add(n.id);
          n = n.parentId === null ? undefined : nodes.get(n.parentId);
        }
      }
      const open = core.query.asks
        .list({ state: 'open', limit: 500 })
        .items.filter(
          (a) =>
            a.kind === 'question' &&
            a.author.startsWith('run:') &&
            a.taskId !== null &&
            near.has(a.taskId) &&
            /approv|批准/i.test(a.body),
        );
      for (const ask of open) {
        const out = core.cmd.asks.answer(
          { actor: 'system', now: this.d.now() },
          { id: ask.id, text: `Approved: ${by}.` },
        );
        this.d.bus.emit('core.events', out.events);
      }
    } catch (err) {
      this.d.log.warn('could not close approval questions', errorFields(err));
    }
  }

  /** The tree's open comment threads, so a sent-back plan carries everything the user left on it. */
  private openComments(rootId: TaskId): string[] {
    const open = this.d.core().query.comments.list({ rootId, state: 'open' });
    if (open.length === 0) return [];
    const shown = open.slice(0, 10).map((t) => {
      const first = t.comments[0]?.body.replace(/\n/g, ' ') ?? '';
      const on = t.field === 'node' ? '' : ` on ${t.field} "${t.quote.slice(0, 60)}"`;
      return `- ${shortId(t.id)}${on}: ${first.slice(0, 200)}`;
    });
    const more =
      open.length > shown.length ? [`- … ${String(open.length - shown.length)} more`] : [];
    return [
      '',
      `Open comments on the plan (${String(open.length)}; capi comment list --root-id ${shortId(rootId)} --state open):`,
      ...shown,
      ...more,
      'Answer and resolve each as you revise (capi comment reply / resolve).',
    ];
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
      if (this.draftedByPerson(root.id)) continue;
      this.d.onSentBack?.(root.id);
      const text = [
        `[plan sent back] The user did not approve the plan "${root.title}" (${shortId(root.id)}). Their note:`,
        ask.answer,
        ...this.openComments(root.id),
        '',
        `Revise the draft tree (capi task set / task new / task move / task block); it stays a draft. ` +
          `When it is ready, run \`capi plan submit ${shortId(root.id)} --note "<what you changed>"\` ` +
          `to put it back in their Needs you. Do not approve it yourself.`,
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

/** Separates the fixed text from the submitter's note, which the TUI shows on the card. */
export const NOTE_MARK = '\n---\n';

function reviewBody(root: TaskNode, note: string | undefined, byPerson: boolean): string {
  const id = shortId(root.id);
  const n = note?.trim() ?? '';
  const approve = `Approve: capi plan approve ${id} --expect-version <the top-level task's version, from capi task get ${id}> (TUI: y).`;
  const body = [
    `Plan draft "${root.title}" waits for your review.`,
    byPerson
      ? `${approve} Comment on it in the plan page (TUI: 2, then c).`
      : `${approve} ${PLAN_REVIEW_SEND_BACK} with a note: capi ask answer <this ask> --text "..." (TUI: n).`,
  ].join('\n');
  return n === '' ? body : `${body}${NOTE_MARK}${n}`;
}
