import type { Core } from '@captain/core';
import {
  isLive,
  shortId,
  TaskIdSchema,
  type Actor,
  type AskId,
  type Event,
  type Run,
  type RunId,
  type TaskId,
  type TaskNode,
} from '@captain/protocol';
import type { Bus } from '../../bus.ts';
import { errorFields, type Logger } from '../../log.ts';
import { endedForRestart, type StartRunRequest } from '../runs/index.ts';
import { clearStartFailure, raiseStartFailure, startBlocked } from './stuck.ts';

export interface LeaderDeps {
  core(): Core;
  startRun(req: StartRunRequest, actor: Actor): Promise<Run>;
  sendToRun(runId: RunId, text: string): Promise<unknown>;
  stopRun(runId: RunId): Promise<unknown>;
  now(): string;
  defaultModel: string;
  bus: Bus;
  log: Logger;
  /**
   * Hand a tree whose subtasks are all done to verification (task.verify), when verification runs
   * on its own. Unset: the leader is asked to do it.
   */
  verifyTree?: (rootId: TaskId) => Promise<unknown>;
}

const FINISHED = new Set(['done', 'cancelled']);

/** A run that holds or is about to hold a process. */
const alive = (r: Run): boolean => r.state === 'queued' || isLive(r.state);

/**
 * What a leader is for (§11). The brief says it because the role prompt is shared by every
 * adapter and stays short; the commands here are the ones its permissions allow.
 */
const LEADER_GUIDE = `## You lead this task

Subtasks below run on their own: Captain starts each ready leaf as a worker. You do not implement.
Your job:
- Questions from workers come to you first. Answer with \`capi ask answer <id> --text "…"\`; if you
  can't, hand it to the person with \`capi ask route <id> --route-to user\`.
- Keep the subtree right: add work with \`capi task new "<title>" --parent <id> --phase draft --brief … --acceptance …\`,
  then approve that new subtask (its own id and version, from the create's result, never this
  task's): \`capi plan approve <subtask id> --expect-version <its version>\`; change order with \`capi task block\` / \`unblock\`.
- A done subtask whose branch conflicts with this task's branch is sent back to a worker, which
  resolves it; you get an ask only if that fails twice. Then restart its worker with what to keep.
- Captain tells you when a subtask changes state or a worker stops. A failed or stopped task is not
  restarted on its own: decide whether to restart it (\`capi run start <task>\`), change it, or ask the person.
- When every subtask is done, Captain hands this task to its verifier (or, if it says so, asks you to
  set it to verify: \`capi task set <id> --intent verify --expect-version <v>\`, reading <v> with
  \`capi task get <id> --json\` first).
- A failed check of a task in your tree (a verify_fail ask) needs an action, not only an answer:
  add a subtask that closes the gap (when it is done the task is verified again), or tell its
  worker what to change (\`capi run send\`). Your answer to the ask starts one more check of a
  task nobody works on; after a few failed checks the person decides.
- Anything the person must decide or approve goes to them with
  \`capi ask create --task-id <id> --body "…"\`: your terminal is not watched. (A turn you end on
  a question is filed for them anyway.)
- Write every message and answer in the language of this task's title and brief.
- Do not poll: every change in your tree and every question for you comes to you as a message,
  with the tree's state and your open asks. Act on it, then end your turn and wait for the next one.
  Look things up only when a message leaves you unsure.
- You can read files, git history and PRs, and run \`capi\` and other commands, but this directory
  and its git history are read-only for you: you cannot edit or commit. When code must change,
  add a subtask or send the work back to its worker. A command that fails on a read-only file
  means exactly that; the \`capi\` commands above always work.`;

/**
 * One leader run per top-level task that is being worked on (§11): started when the task has
 * approved subtasks still to do, told about changes in its tree, stopped when the task is finished.
 * Like workers, a leader is started at most once per task (tasks.leader_run_id records it); a
 * crashed leader is resumed by recovery, an ended one waits for a person.
 */
export class Leaders {
  private readonly d: LeaderDeps;
  private readonly notes = new Map<TaskId, string[]>();
  private readonly toldDone = new Set<TaskId>();
  /** Roots whose leader failed to start, at that version: retried once the task changes. */
  private readonly failed = new Map<TaskId, number>();

  constructor(deps: LeaderDeps) {
    this.d = deps;
  }

  /** Collect what a leader should hear about; sent on the next pass, one message per leader. */
  observe(events: readonly Event[]): void {
    const nodes = this.d.core().query.tasks.nodes();
    const rootOf = (id: TaskId | null): TaskNode | undefined => {
      let n = id === null ? undefined : nodes.get(id);
      while (n !== undefined && n.parentId !== null) {
        const up = nodes.get(n.parentId);
        if (up === undefined) break;
        n = up;
      }
      return n;
    };
    const intentOf = (v: unknown): unknown =>
      typeof v === 'object' && v !== null ? (v as { intent?: unknown }).intent : undefined;
    for (const e of events) {
      // The daemon's own state changes count too (a task it sets to verify or done after a PASS):
      // on the Mac mini (12/17) a leader never heard that a middle task went to verify.
      const moved =
        e.type === 'task.updated' && intentOf(e.payload['before']) !== intentOf(e.payload['after']);
      if (e.actor === 'system' && e.type !== 'run.ended' && !moved) continue;
      if (e.type === 'task.updated') {
        const intent = intentOf(e.payload['after']);
        if (typeof intent !== 'string') continue;
        const id = TaskIdSchema.safeParse(e.entityId);
        const task = id.success ? nodes.get(id.data) : undefined;
        const root = rootOf(task?.id ?? null);
        if (task === undefined || root === undefined || task.id === root.id) continue;
        if (e.actor === `run:${root.leaderRunId ?? ''}`) continue;
        this.note(root.id, `Subtask ${shortId(task.id)} "${task.title}" is now ${intent}.`);
      } else if (e.type === 'run.ended') {
        const run = this.d.core().query.runs.get({ id: e.entityId }).run;
        // A run the daemon started again at once (trust dialog) did not stop the worker's work.
        if (run.role !== 'worker' || run.taskId === null || endedForRestart(run)) continue;
        const task = nodes.get(run.taskId);
        const root = rootOf(run.taskId);
        if (task === undefined || root === undefined || task.id === root.id) continue;
        this.note(
          root.id,
          `Worker ${shortId(run.id)} on "${task.title}" stopped (${run.state}); the task is ${task.intent}.`,
        );
      }
    }
  }

  async pass(): Promise<void> {
    const core = this.d.core();
    const nodes = core.query.tasks.nodes();
    const kids = new Map<TaskId, TaskNode[]>();
    for (const n of nodes.values()) {
      if (n.parentId === null || n.archivedAt !== null) continue;
      const list = kids.get(n.parentId);
      if (list === undefined) kids.set(n.parentId, [n]);
      else list.push(n);
    }
    const subtree = (id: TaskId): TaskNode[] =>
      (kids.get(id) ?? []).flatMap((c) => [c, ...subtree(c.id)]);

    for (const root of nodes.values()) {
      if (root.parentId !== null || root.archivedAt !== null) continue;
      const below = subtree(root.id);
      if (below.length === 0) continue;
      const leader = this.currentLeader(root);
      const isAlive = leader !== null && alive(leader);

      if (FINISHED.has(root.intent)) {
        // Every live leader of the tree, not only the recorded one.
        const others = this.d
          .core()
          .query.runs.list({ taskId: root.id, limit: 200 })
          .items.filter((r) => r.role === 'leader' && alive(r) && r.id !== leader?.id);
        if (isAlive) await this.stop(leader.id, root);
        for (const r of others) await this.stop(r.id, root);
        continue;
      }
      const open = below.filter((n) => !FINISHED.has(n.intent));
      // A finished tree whose check fails again (a person's `t` after tightening acceptance) is
      // back in todo with every subtask done: no leaf to start, and its leader was stopped. Left
      // so it sat for good on the Mac mini (12/17) and the person's answer reached nobody. A new
      // leader takes the failure; one per failed check, so a leader that quits isn't restarted.
      const failedCheck =
        open.length === 0 && root.intent === 'todo' && root.phase === 'approved'
          ? unansweredFailure(core, root.id, below)
          : null;
      if (failedCheck !== null && !isAlive) {
        if (leader !== null && leader.createdAt >= failedCheck.createdAt) continue;
        if (this.failed.get(root.id) === root.version || startBlocked(core, root)) continue;
        // In its brief, not as news: news waits for the next pass, which may not come.
        await this.start(
          root,
          `## Checked again: it no longer holds\n\nThis task was finished, then checked again, and it no longer holds:\n${failedCheck.body}\n\nAdd subtasks for what is missing (\`capi task new <title> --parent ${root.id} --phase draft …\`, then \`capi plan approve\` each new subtask: this task is approved already); Captain checks the task again once they are done. ${failedCheck.routeTo === 'user' ? `The failed check (ask ${failedCheck.id}) is with the person; you can't answer it. If you think nothing needs to change, tell them why with \`capi ask create --task-id ${root.id} --body "…"\`. Their answer comes to you.` : `If nothing needs to change, answer the ask ${failedCheck.id} and say why. The person may answer it too; you will hear that.`}`,
        );
        continue;
      }
      if (leader === null) {
        // Start only for a plan that is under way: approved and with work left.
        if (root.phase !== 'approved' || open.length === 0) continue;
        if (!open.some((n) => n.phase === 'approved')) continue;
        if (this.failed.get(root.id) === root.version || startBlocked(core, root)) continue;
        await this.start(root);
        continue;
      }
      if (!isAlive) continue;
      // A task between the root and the leaves is never a ready leaf, so no worker takes it: once
      // its own subtasks are done it is verified like the root (blackbox m3/journey, 12/17).
      for (const mid of below) {
        const own = kids.get(mid.id) ?? [];
        if (own.length === 0 || mid.intent !== 'todo' || mid.phase !== 'approved') continue;
        if (!own.every((c) => FINISHED.has(c.intent))) {
          this.toldDone.delete(mid.id);
          continue;
        }
        if (this.toldDone.has(mid.id)) continue;
        this.toldDone.add(mid.id);
        if (this.d.verifyTree === undefined) {
          this.note(
            root.id,
            `Every subtask of ${shortId(mid.id)} "${mid.title}" is done. Check it against its acceptance, then set it to verify.`,
          );
        } else {
          await this.handOver(mid, root.id);
        }
      }
      // Not while its last check's failure is open: checking again before anyone acted on it
      // would only fail again.
      if (open.length === 0 && failedCheck === null && !this.toldDone.has(root.id)) {
        this.toldDone.add(root.id);
        if (this.d.verifyTree === undefined || root.intent !== 'todo') {
          this.note(
            root.id,
            "Every subtask is done. Check the result against this task's acceptance, then set it to verify.",
          );
        } else {
          // Done by the daemon, not left to the leader: on the Mac mini (12/16) a Haiku leader
          // had a command refused here, decided it could not set verify, and the tree sat for 13 min.
          await this.handOver(root);
        }
      }
      if (open.length > 0) this.toldDone.delete(root.id);
      await this.flush(root, leader.id);
    }
  }

  /**
   * The tree's leader run. After a daemon restart the recorded run is interrupted and a resumed run
   * carries on its session; follow the resume chain and record the newest one, or the leader would
   * hear nothing and never be stopped.
   */
  private currentLeader(root: TaskNode): Run | null {
    const core = this.d.core();
    const leaders = core.query.runs
      .list({ taskId: root.id, limit: 200 })
      .items.filter((r) => r.role === 'leader');
    // A leader someone started by hand (`capi run start --role leader`) is the tree's leader too:
    // unrecorded, the scheduler started a second one beside it, and finishing the tree stopped
    // only that one (#182 thread, 12/17).
    const adopt = (run: Run): Run => {
      const out = core.cmd.tasks.setLeader(
        { actor: 'system', now: this.d.now() },
        { id: root.id, runId: run.id },
      );
      this.d.bus.emit('core.events', out.events);
      this.d.log.info('leader adopted', { task: root.id, run: run.id });
      return run;
    };
    const live = leaders.find(alive);
    if (root.leaderRunId === null) return live === undefined ? null : adopt(live);
    let leader = core.query.runs.get({ id: root.leaderRunId }).run;
    if (alive(leader)) return leader;
    const seen = new Set<RunId>([leader.id]);
    for (;;) {
      const from: RunId = leader.id;
      const next = leaders.find((r) => r.resumedFrom === from && !seen.has(r.id));
      if (next === undefined) break;
      seen.add(next.id);
      leader = next;
    }
    if (!alive(leader) && live !== undefined) return adopt(live);
    if (leader.id === root.leaderRunId) return leader;
    const out = core.cmd.tasks.setLeader(
      { actor: 'system', now: this.d.now() },
      { id: root.id, runId: leader.id },
    );
    this.d.bus.emit('core.events', out.events);
    this.d.log.info('leader resumed', { task: root.id, run: leader.id });
    return leader;
  }

  /** Every subtask of `task` is done: set it to verify and start its verifier (§13). */
  private async handOver(task: TaskNode, rootId: TaskId = task.id): Promise<void> {
    const core = this.d.core();
    const which = task.id === rootId ? 'this task' : `${shortId(task.id)} "${task.title}"`;
    try {
      const out = core.cmd.tasks.update(
        { actor: 'system', now: this.d.now() },
        { id: task.id, expectVersion: task.version, patch: { intent: 'verify' } },
      );
      this.d.bus.emit('core.events', out.events);
      await this.d.verifyTree?.(task.id);
      this.note(
        rootId,
        `Every subtask of ${which} is done. Captain set it to verify and started its verifier against its acceptance; you will hear the result. If it fails, decide what to change.`,
      );
    } catch (err) {
      this.d.log.warn('could not hand a finished tree to verification', {
        task: task.id,
        ...errorFields(err),
      });
      this.note(
        rootId,
        `Every subtask of ${which} is done. Check the result against its acceptance, then set it to verify.`,
      );
    }
  }

  private note(rootId: TaskId, line: string): void {
    const list = this.notes.get(rootId) ?? [];
    list.push(line);
    this.notes.set(rootId, list);
  }

  private async flush(root: TaskNode, leaderId: RunId): Promise<void> {
    const lines = this.notes.get(root.id);
    if (lines === undefined || lines.length === 0) return;
    this.notes.delete(root.id);
    try {
      await this.d.sendToRun(
        leaderId,
        `[captain] News in your tree "${root.title}":\n${lines.map((l) => `- ${l}`).join('\n')}\n\n${this.snapshot(root, leaderId)}`,
      );
    } catch (err) {
      this.d.log.warn('could not tell the leader', { leader: leaderId, ...errorFields(err) });
    }
  }

  /**
   * Where the tree stands, sent with every piece of news so the leader need not look it up: on the
   * Mac mini (12/16) a Haiku leader polled `task tree` and `ask list` until its context reached
   * 224k tokens and it cost 95% of the run.
   */
  private snapshot(root: TaskNode, leaderId: RunId): string {
    const core = this.d.core();
    const nodes = core.query.tasks.nodes();
    const lines: string[] = [];
    const walk = (id: TaskId, depth: number): void => {
      const kids = [...nodes.values()]
        .filter((n) => n.parentId === id && n.archivedAt === null)
        .sort((a, b) => a.ord - b.ord);
      for (const n of kids) {
        lines.push(`${'  '.repeat(depth)}- ${n.id} "${n.title}": ${n.intent}`);
        walk(n.id, depth + 1);
      }
    };
    walk(root.id, 0);
    const asks = core.query.asks
      .list({ state: 'open', routeTo: `leader:${leaderId}`, limit: 20 })
      .items.map((a) => `- ${a.id} (${a.kind}): ${a.body.split('\n')[0]?.slice(0, 160) ?? ''}`);
    return [
      `Tree now (version ${root.version} of ${root.id}):`,
      ...lines,
      asks.length === 0 ? 'No open asks for you.' : `Open asks for you:\n${asks.join('\n')}`,
    ].join('\n');
  }

  /** Whether the leader started; a failure is logged and filed as an ask. */
  private async start(root: TaskNode, extra?: string): Promise<boolean> {
    const core = this.d.core();
    try {
      const brief = `${core.query.tasks.brief({ id: root.id }).brief}\n\n${LEADER_GUIDE.replaceAll('<id>', root.id)}${extra === undefined ? '' : `\n\n${extra}`}`;
      const run = await this.d.startRun(
        {
          taskId: root.id,
          role: 'leader',
          brief,
          model: root.model ?? this.d.defaultModel,
          ...(root.effort === null ? {} : { effort: root.effort }),
        },
        'system',
      );
      const out = core.cmd.tasks.setLeader(
        { actor: 'system', now: this.d.now() },
        { id: root.id, runId: run.id },
      );
      this.d.bus.emit('core.events', out.events);
      this.notes.delete(root.id);
      this.d.log.info('leader started', { task: root.id, run: run.id });
      clearStartFailure({ core, bus: this.d.bus, now: this.d.now() }, root.id);
      return true;
    } catch (err) {
      this.failed.set(root.id, root.version);
      this.d.log.error('could not start a leader', { task: root.id, ...errorFields(err) });
      // Only a log line before (12/17): the tree just sat there, and nobody saw why.
      try {
        raiseStartFailure({ core, bus: this.d.bus, now: this.d.now() }, root, 'the leader of', err);
      } catch (askErr) {
        this.d.log.error('could not raise an ask', errorFields(askErr));
      }
      return false;
    }
  }

  private async stop(runId: RunId, root: TaskNode): Promise<void> {
    try {
      await this.d.stopRun(runId);
      this.d.log.info('leader stopped: its task is finished', { task: root.id, run: runId });
    } catch (err) {
      this.d.log.warn('could not stop a leader', { run: runId, ...errorFields(err) });
    }
  }
}

/**
 * The open verify_fail ask on a tree's root that nothing has answered yet: no subtask changed since
 * it was filed. Once one has (the leader added work and it got done), the tree is checked again.
 */
function unansweredFailure(
  core: Core,
  rootId: TaskId,
  below: readonly TaskNode[],
): { id: AskId; body: string; createdAt: string; routeTo: string } | null {
  const ask = core.query.asks
    .list({ taskId: rootId, state: 'open', limit: 200 })
    .items.find((a) => a.kind === 'verify_fail');
  if (ask === undefined) return null;
  return below.some((n) => n.updatedAt > ask.createdAt) ? null : ask;
}
