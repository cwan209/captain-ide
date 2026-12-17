import type { Core, CommandOutput, Ctx } from '@captain/core';
import { shortId, TaskIdSchema, type Event, type Task, type TaskId } from '@captain/protocol';
import type { Bus } from '../../bus.ts';
import { errorFields, type Logger } from '../../log.ts';
import type { GhOptions, GhResult } from './gh.ts';
import type { GitResult } from './git.ts';
import { branchOf, type Worktrees } from './worktrees.ts';

/** `draft` (default): a draft PR, ready for review once the person looks. `off`: nothing. */
export type ShipMode = 'draft' | 'ready' | 'off';

export interface ShipDeps {
  core(): Core;
  worktrees: Worktrees;
  bus: Bus;
  log: Logger;
  now(): string;
  mode(): ShipMode;
  gh(args: readonly string[], opts: GhOptions): Promise<GhResult>;
  git(cwd: string, args: readonly string[]): Promise<GitResult>;
}

const PR_URL = /https:\/\/github\.com\/[\w.-]+\/[\w.-]+\/pull\/\d+/;

/**
 * A finished tree goes out as a pull request (§19.3, #105; Luke 12/17: "open it automatically").
 * When a top-level task becomes done and its newest verdict is a pass, the daemon pushes the tree's
 * integration branch `captain/<root>` to `origin` and opens a draft PR from it to the default
 * branch, with the person's own git and gh logins. Leaders and workers cannot: a leader is locked
 * read-only, and a worker's branch is only one part of the tree. Anything that fails becomes an ask.
 */
export class ShipTrees {
  private readonly d: ShipDeps;
  private off: (() => void) | null = null;
  private readonly inFlight = new Set<TaskId>();

  constructor(deps: ShipDeps) {
    this.d = deps;
  }

  start(): void {
    if (this.off !== null) return;
    this.off = this.d.bus.on('core.events', (events) => {
      for (const id of doneRoots(events, this.d.core())) {
        void this.ship(id).catch((err: unknown) => {
          this.d.log.error('shipping a finished tree failed', { task: id, ...errorFields(err) });
        });
      }
    });
  }

  stop(): void {
    this.off?.();
    this.off = null;
  }

  private ctx(): Ctx {
    return { actor: 'system', now: this.d.now() };
  }

  private publish<R>(out: CommandOutput<R>): R {
    if (out.events.length > 0) this.d.bus.emit('core.events', out.events);
    return out.result;
  }

  async ship(rootId: TaskId): Promise<string | null> {
    const mode = this.d.mode();
    if (mode === 'off' || this.inFlight.has(rootId)) return null;
    const core = this.d.core();
    const { task } = core.query.tasks.get({ id: rootId });
    if (task.parentId !== null || task.intent !== 'done') return null;
    if (core.query.verdicts.list(rootId)[0]?.result !== 'pass') return null;
    const rec = core.query.worktrees.forTask(rootId);
    if (rec === null) return null;
    this.inFlight.add(rootId);
    try {
      return await this.push(task, rec.repo, mode);
    } finally {
      this.inFlight.delete(rootId);
    }
  }

  private async push(task: Task, repo: string, mode: 'draft' | 'ready'): Promise<string | null> {
    const branch = branchOf(task.id);
    const base = (await this.d.worktrees.defaultRef(repo)).replace(/^refs\/heads\//, '');
    const ahead = await this.d.git(repo, ['rev-list', '--count', `${base}..${branch}`]);
    if (ahead.code !== 0 || ahead.stdout.trim() === '0') {
      this.note(task.id, `Nothing to open a PR for: ${branch} has no commits beyond ${base}.`);
      return null;
    }
    const pushed = await this.d.git(repo, ['push', 'origin', `${branch}:${branch}`]);
    if (pushed.code !== 0) {
      this.ask(task, `Could not push ${branch} to origin: ${pushed.stderr.trim()}`);
      return null;
    }
    const existing = await this.d.gh(
      ['pr', 'list', '--head', branch, '--state', 'all', '--json', 'url', '--limit', '1'],
      { cwd: repo },
    );
    const known = existing.code === 0 ? PR_URL.exec(existing.stdout)?.[0] : undefined;
    if (known !== undefined) {
      this.note(task.id, `Pushed ${branch}; it already has a PR: ${known}`);
      return known;
    }
    const args = ['pr', 'create', '--head', branch, '--base', base, '--title', task.title];
    const created = await this.d.gh(
      [...args, '--body', this.body(task), ...(mode === 'draft' ? ['--draft'] : [])],
      { cwd: repo },
    );
    const url = created.code === 0 ? PR_URL.exec(created.stdout)?.[0] : undefined;
    if (url === undefined) {
      // An origin on this disk (a test setup, a bare repo) has no PRs: the push was the whole job,
      // and an ask about it was noise for the person (Mac mini 12/17).
      if ((await this.d.worktrees.localOriginDir(repo)) !== undefined) {
        this.note(task.id, `Pushed ${branch} to origin, a local repository: no PR to open.`);
        return null;
      }
      this.ask(task, `Pushed ${branch}, but gh could not open a PR: ${created.stderr.trim()}`);
      return null;
    }
    // Same prefix as an attached PR, so the task's Links show it.
    this.note(
      task.id,
      `PR attached (opened by Captain${mode === 'draft' ? ', draft' : ''}): ${url}`,
    );
    this.d.log.info('finished tree shipped', { task: task.id, url });
    return url;
  }

  private body(task: Task): string {
    const core = this.d.core();
    const verdict = core.query.verdicts.list(task.id)[0];
    const kids = core.query.tasks
      .tree({ rootId: task.id })
      .nodes.filter((n) => n.id !== task.id)
      .map((n) => `- ${n.title}`);
    return [
      task.brief,
      task.acceptance === '' ? '' : `## Acceptance\n\n${task.acceptance}`,
      kids.length === 0 ? '' : `## Tasks\n\n${kids.join('\n')}`,
      verdict === undefined ? '' : `## Verification\n\n${verdict.summary}`,
      `_Opened by Captain for task ${shortId(task.id)} after its tree passed verification._`,
    ]
      .filter((s) => s.trim() !== '')
      .join('\n\n');
  }

  private note(id: TaskId, text: string): void {
    this.publish(this.d.core().cmd.tasks.log(this.ctx(), { id, kind: 'note', text }));
  }

  private ask(task: Task, text: string): void {
    this.note(task.id, text);
    this.publish(
      this.d.core().cmd.asks.create(this.ctx(), {
        kind: 'event',
        routeTo: 'user',
        taskId: task.id,
        body: `Task ${shortId(task.id)} "${task.title}" passed verification. ${text}`,
      }),
    );
  }
}

/** Top-level tasks an event batch moved to done. */
function doneRoots(events: readonly Event[], core: Core): TaskId[] {
  const out = new Set<TaskId>();
  for (const e of events) {
    if (e.type !== 'task.updated') continue;
    const after = e.payload['after'];
    const intent =
      typeof after === 'object' && after !== null
        ? (after as { intent?: unknown }).intent
        : undefined;
    if (intent !== 'done') continue;
    const id = TaskIdSchema.safeParse(e.entityId);
    if (!id.success) continue;
    if (core.query.tasks.get({ id: id.data }).task.parentId === null) out.add(id.data);
  }
  return [...out];
}
