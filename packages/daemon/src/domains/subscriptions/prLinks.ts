import type { Core, CommandOutput, Ctx } from '@captain/core';
import { ChangeSchema, shortId, type Event, type TaskId, type Watch } from '@captain/protocol';
import type { Bus } from '../../bus.ts';
import { errorFields, type Logger } from '../../log.ts';

export interface PrLinksDeps {
  core(): Core;
  bus: Bus;
  log: Logger;
  now?: () => string;
  /** Starts task.verify; a merged PR's task is checked like one an agent handed over. */
  verify?: (taskId: TaskId) => Promise<unknown>;
}

/** What a task's agents hear about its PR (§14.4): they handle it, its leader is told. */
const WAKE_KINDS = ['pr.ci_failed', 'pr.changes_requested', 'pr.conflict', 'pr.commented'];

const TASK_BRANCH = /^captain\/(t_[0-9a-f]{32})$/;
const PR_URL = /https:\/\/github\.com\/([\w.-]+\/[\w.-]+)\/pull\/(\d+)/g;

/** `https://github.com/o/r/pull/12` and friends in free text → `o/r#12` keys with their URLs. */
export function prsIn(text: string): { key: string; url: string }[] {
  const out = new Map<string, string>();
  for (const m of text.matchAll(PR_URL)) {
    const [url, repo, n] = m;
    if (repo !== undefined && n !== undefined) out.set(`${repo}#${n}`, url);
  }
  return [...out].map(([key, url]) => ({ key, url }));
}

/**
 * PR auto-attach (§12, #105): a PR becomes its task's when its head branch is the task's
 * (`captain/<task>`, seen by the github-pr source) or when the task's agent names it at the end of
 * a turn. Attaching logs it on the task (Links show it) and subscribes the task to it. Merged moves
 * the task to verify; closed unmerged blocks it and asks the person. All code, no LLM on the path.
 */
export class PrLinks {
  private readonly d: PrLinksDeps;
  private off: (() => void) | null = null;

  constructor(deps: PrLinksDeps) {
    this.d = deps;
  }

  private ctx(): Ctx {
    return { actor: 'system', now: this.d.now?.() ?? new Date().toISOString() };
  }

  private publish<R>(out: CommandOutput<R>): R {
    if (out.events.length > 0) this.d.bus.emit('core.events', out.events);
    return out.result;
  }

  start(): void {
    const offEvents = this.d.bus.on('core.events', (events) => {
      this.guard(() => {
        for (const e of events) this.onEvent(e);
      });
    });
    const offAgent = this.d.bus.on('run.agent_event', (env) => {
      if (env.event.t !== 'turn_ended' || env.event.lastMessage === undefined) return;
      const text = env.event.lastMessage;
      this.guard(() => {
        const taskId = this.d.core().query.runs.get({ id: env.runId }).run.taskId;
        if (taskId === null) return;
        for (const pr of prsIn(text)) this.attach(taskId, pr.key, pr.url, `named by its agent`);
      });
    });
    this.off = () => {
      offEvents();
      offAgent();
    };
  }

  stop(): void {
    this.off?.();
    this.off = null;
  }

  private guard(fn: () => void): void {
    try {
      fn();
    } catch (err) {
      this.d.log.warn('PR auto-attach failed', errorFields(err));
    }
  }

  private onEvent(e: Event): void {
    if (e.type !== 'source.observed') return;
    const change = ChangeSchema.safeParse(e.payload['change']);
    const key = e.payload['itemKey'];
    if (!change.success || typeof key !== 'string') return;
    const data = change.data.data;
    const url = typeof data['url'] === 'string' ? data['url'] : '';
    const head = typeof data['headRef'] === 'string' ? data['headRef'] : '';
    const own = TASK_BRANCH.exec(head)?.[1];
    if (own !== undefined && this.exists(own)) this.attach(own, key, url, `its branch ${head}`);
    if (change.data.kind === 'pr.merged' || change.data.kind === 'pr.closed') {
      for (const taskId of this.tasksOf(key)) this.finished(taskId, key, url, change.data.kind);
    }
  }

  private exists(id: string): boolean {
    try {
      this.d.core().query.tasks.get({ id });
      return true;
    } catch {
      return false;
    }
  }

  /** Tasks this PR is attached to: they hold the subscription attach made for it. */
  tasksOf(key: string): TaskId[] {
    return this.d
      .core()
      .query.sources.watches({})
      .items.filter(
        (w): w is Watch & { taskId: TaskId } => w.taskId !== null && isAttachWatch(w, key),
      )
      .map((w) => w.taskId);
  }

  attach(taskId: string, key: string, url: string, why: string): boolean {
    const core = this.d.core();
    const { task } = core.query.tasks.get({ id: taskId });
    if (task.intent === 'done' || task.intent === 'cancelled' || task.archivedAt !== null) {
      return false;
    }
    if (this.tasksOf(key).includes(task.id)) return false;
    this.publish(
      core.cmd.sources.addWatch(this.ctx(), {
        taskId: task.id,
        match: { kind: { in: WAKE_KINDS }, itemKey: { eq: key } },
        actions: [{ do: 'wake_run' }, { do: 'wake_leader' }],
        until: 'task_closed',
      }),
    );
    this.publish(
      core.cmd.tasks.log(this.ctx(), {
        id: task.id,
        kind: 'note',
        text: `PR attached (${why}): ${url === '' ? key : url}`,
      }),
    );
    this.d.log.info('PR attached', { task: task.id, pr: key, why });
    return true;
  }

  private finished(taskId: TaskId, key: string, url: string, kind: string): void {
    const core = this.d.core();
    const { task } = core.query.tasks.get({ id: taskId });
    if (task.intent === 'done' || task.intent === 'cancelled') return;
    const merged = kind === 'pr.merged';
    const intent = merged ? 'verify' : 'blocked';
    if (task.intent !== intent) {
      this.publish(
        core.cmd.tasks.update(this.ctx(), {
          id: task.id,
          expectVersion: task.version,
          patch: { intent },
        }),
      );
    }
    // Mac mini 12/17: the task sat in verify with no verifier, since only an agent handing over
    // starts one automatically.
    if (merged) {
      void this.d.verify?.(task.id).catch((err: unknown) => {
        this.d.log.warn('could not verify a task whose PR merged', {
          task: task.id,
          ...errorFields(err),
        });
      });
    }
    if (!merged) {
      this.publish(
        core.cmd.asks.create(this.ctx(), {
          kind: 'event',
          routeTo: 'user',
          taskId: task.id,
          body: `PR ${key} of task ${shortId(task.id)} was closed without merging; the task is blocked.\n${url}`,
        }),
      );
    }
  }
}

/** The subscription `attach` makes: it names exactly this PR by its item key. */
export function isAttachWatch(w: Watch, key: string): boolean {
  const t = w.match['itemKey'];
  return typeof t === 'object' && !Array.isArray(t) && 'eq' in t && t.eq === key;
}
