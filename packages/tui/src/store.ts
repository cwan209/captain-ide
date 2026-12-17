import {
  type CallOptions,
  type Event,
  METHODS,
  type MethodName,
  type ParamsOf,
  type ResultOf,
  TaskSchema,
  type Topic,
} from '@captain/protocol';
import type { ClientOptions, Connection } from '@captain/cli';
import { type Data, EMPTY, linksFrom } from './model.ts';
import { parsePr, prKey } from './pr.ts';

const TOPICS: readonly Topic[] = ['task', 'run', 'ask', 'captain', 'source'];
/** Events come in bursts (a run's hooks, a tree materializing); one refetch per burst. */
const DEBOUNCE_MS = 60;
const RECONNECT_MS = 1000;
const PREFETCH_MAX = 40;
const PREFETCH_PARALLEL = 2;

type Part = 'tree' | 'runs' | 'asks' | 'captain';
const PART_OF = new Map<string, Part>([
  ['task', 'tree'],
  ['run', 'runs'],
  ['ask', 'asks'],
  ['captain', 'captain'],
]);

/**
 * The daemon's state for the views. Simple on purpose: any event of a kind refetches that kind's
 * list (task.tree, run.list, ask.trees, captain.history), never patches it by hand, so the TUI can't
 * drift from what the daemon derives (badges, display state).
 */
export class Store {
  data: Data = EMPTY;
  private conn: Connection | null = null;
  private dirty = new Set<Part>();
  private timer: ReturnType<typeof setTimeout> | null = null;
  private linkTasks = new Set<string>();
  private prUrls = new Set<string>();
  private prTimer: ReturnType<typeof setTimeout> | null = null;
  /** Tasks whose diff a panel shows, newest last; a few, since each is a git call. */
  private codeTasks: string[] = [];
  private codeTimer: ReturnType<typeof setTimeout> | null = null;
  /** Diffs read before the last change: shown at once when picked, read again behind them. */
  private codeStale = new Set<string>();
  private codeLoading = new Set<string>();
  /** Asked again while a read was in flight: that read may predate the change. */
  private codeAgain = new Set<string>();
  /** Reads that failed: not read ahead again until something changes (no retry loop per frame). */
  private codeFailed = new Set<string>();
  /** Nodes of the open tree whose diff is read ahead, a couple at a time (#184). */
  private codeQueue: string[] = [];
  private codeAhead = 0;
  /** Trees whose plan tab is open: PLAN.md is regenerated from the tree, so any task event counts. */
  private planRoots = new Set<string>();
  private planTimer: ReturnType<typeof setTimeout> | null = null;
  private stopped = false;
  private readonly listeners: (() => void)[] = [];

  private readonly opts: ClientOptions;
  private readonly connect: (o: ClientOptions) => Promise<Connection>;

  constructor(opts: ClientOptions, connect: (o: ClientOptions) => Promise<Connection>) {
    this.opts = opts;
    this.connect = connect;
  }

  onChange(fn: () => void): void {
    this.listeners.push(fn);
  }

  private set(patch: Partial<Data>): void {
    this.data = { ...this.data, ...patch };
    for (const l of this.listeners) l();
  }

  /** A method, not the field: TS would narrow the field across the awaits in start(). */
  private halted(): boolean {
    return this.stopped;
  }

  async start(): Promise<void> {
    while (!this.halted()) {
      try {
        const conn = await this.connect(this.opts);
        this.conn = conn;
        const closed = new Promise<void>((resolve) => {
          conn.onClose?.(() => {
            resolve();
          });
        });
        conn.subscribe?.(TOPICS, (e) => {
          this.onEvent(e);
        });
        await this.refresh(['tree', 'runs', 'asks', 'captain']);
        this.set({ connected: true, loaded: true, error: null });
        for (const url of this.prUrls) void this.loadPr(url);
        for (const t of this.data.diffs.keys()) this.codeStale.add(t);
        this.codeFailed.clear();
        for (const t of this.codeTasks) void this.loadCode(t);
        for (const r of this.planRoots) void this.loadPlan(r);
        await closed;
      } catch (e) {
        this.set({ error: e instanceof Error ? e.message : String(e) });
      }
      this.conn = null;
      if (this.halted()) return;
      this.set({ connected: false });
      await new Promise((r) => setTimeout(r, RECONNECT_MS));
    }
  }

  stop(): void {
    this.stopped = true;
    if (this.timer) clearTimeout(this.timer);
    if (this.codeTimer) clearTimeout(this.codeTimer);
    if (this.planTimer) clearTimeout(this.planTimer);
    this.conn?.close();
  }

  async call<M extends MethodName>(
    method: M,
    params: ParamsOf<M>,
    opts: CallOptions = {},
  ): Promise<ResultOf<M>> {
    const conn = this.conn;
    if (!conn) throw new Error('not connected to captaind');
    const result = METHODS[method].result.parse(
      await conn.call(method, params, opts),
    ) as ResultOf<M>;
    if (opts.dryRun !== true) this.applyTask(result);
    return result;
  }

  /**
   * A call that returns the task it changed: take its fields now rather than when the event's
   * re-read lands. Otherwise a second edit right after the first carries the old version and is
   * refused as a conflict with the person's own edit (seen as a CI flake, #179).
   */
  private applyTask(result: unknown): void {
    if (typeof result !== 'object' || result === null || !('task' in result)) return;
    const parsed = TaskSchema.safeParse(result.task);
    if (!parsed.success) return;
    const t = parsed.data;
    const i = this.data.nodes.findIndex((n) => n.id === t.id);
    const cur = this.data.nodes[i];
    if (cur === undefined || cur.version >= t.version) return;
    const nodes = [...this.data.nodes];
    nodes[i] = { ...cur, ...t };
    this.set({ nodes });
  }

  /** Read the tree again now: after a CAS conflict, so the next edit starts from what is stored. */
  async reload(): Promise<void> {
    await this.refresh(['tree']);
  }

  /** Keep this task's links fresh from now on (the task page and Home's selection ask for it). */
  watchLinks(taskId: string): void {
    if (this.linkTasks.has(taskId)) return;
    this.linkTasks.add(taskId);
    void this.loadLinks(taskId);
  }

  /** The task in focus (task page selection, Home's top-level task): keep its diff fresh. */
  watchCode(taskId: string): void {
    if (this.codeTasks.at(-1) === taskId) return;
    this.codeTasks = [...this.codeTasks.filter((t) => t !== taskId), taskId].slice(-4);
    if (!this.data.diffs.has(taskId) || this.codeStale.has(taskId)) void this.loadCode(taskId);
  }

  /**
   * Read the diffs of the tree on screen ahead of the selection: each is a few git calls, and read
   * only when a node was picked, its 改动 rows came about a second late (#184).
   */
  prefetchCode(taskIds: readonly string[]): void {
    for (const t of taskIds.slice(0, PREFETCH_MAX))
      if (
        !this.data.diffs.has(t) &&
        !this.codeLoading.has(t) &&
        !this.codeFailed.has(t) &&
        !this.codeQueue.includes(t)
      )
        this.codeQueue.push(t);
    this.pumpCode();
  }

  private pumpCode(): void {
    while (this.codeAhead < PREFETCH_PARALLEL && this.conn !== null) {
      const t = this.codeQueue.shift();
      if (t === undefined) return;
      if (this.data.diffs.has(t) || this.codeLoading.has(t)) continue;
      this.codeAhead++;
      void this.loadCode(t).finally(() => {
        this.codeAhead--;
        this.pumpCode();
      });
    }
  }

  private async loadCode(taskId: string): Promise<void> {
    if (this.codeLoading.has(taskId)) {
      this.codeAgain.add(taskId);
      return;
    }
    this.codeLoading.add(taskId);
    try {
      const diff = await this.call('code.diff', { taskId });
      this.codeStale.delete(taskId);
      this.codeFailed.delete(taskId);
      const diffs = new Map(this.data.diffs);
      diffs.set(taskId, diff);
      this.set({ diffs });
    } catch {
      // An older daemon without code.* or a dropped connection: no 改动 rows, the rest still works.
      this.codeFailed.add(taskId);
    } finally {
      this.codeLoading.delete(taskId);
    }
    if (this.codeAgain.delete(taskId)) await this.loadCode(taskId);
  }

  /** One file's patch in a task's diff (enter on a 改动 row). */
  async patch(taskId: string, path: string): Promise<{ text: string; truncated: boolean }> {
    const r = await this.call('code.diff', { taskId, path });
    return {
      text: r.patch ?? '（二进制文件，没有文本 diff）',
      truncated: r.truncated,
    };
  }

  /** The plan tab shows this tree: load its PLAN.md and keep it fresh. */
  watchPlan(rootId: string): void {
    if (this.planRoots.has(rootId)) return;
    this.planRoots.add(rootId);
    void this.loadPlan(rootId);
  }

  private async loadPlan(rootId: string): Promise<void> {
    await Promise.all([this.loadPlanDoc(rootId), this.loadComments(rootId)]);
  }

  private async loadComments(rootId: string): Promise<void> {
    try {
      const r = await this.call('comment.list', { rootId });
      const comments = new Map(this.data.comments);
      comments.set(rootId, r.threads);
      this.set({ comments });
    } catch {
      // As for the plan: an older daemon or a dropped connection; asked again on the next event.
    }
  }

  private async loadPlanDoc(rootId: string): Promise<void> {
    try {
      const r = await this.call('plan.get', { id: rootId });
      const plans = new Map(this.data.plans);
      plans.set(rootId, {
        prose: r.plan?.prose ?? '',
        version: r.plan?.version ?? 0,
        markdown: r.markdown,
        sections: r.sections,
      });
      this.set({ plans });
    } catch {
      // A deleted tree, an older daemon without plan.get, a dropped connection: the tab says
      // "loading"; the next event or reconnect asks again.
    }
  }

  private onEvent(e: Event): void {
    // Comment events come as task events too (entity task, payload.threadId).
    if (e.entity === 'task' && this.planRoots.size > 0) {
      this.planTimer ??= setTimeout(() => {
        this.planTimer = null;
        for (const r of this.planRoots) void this.loadPlan(r);
      }, 200);
    }
    if (e.entity === 'task' || e.entity === 'run') this.codeFailed.clear();
    if ((e.entity === 'task' || e.entity === 'run') && this.data.diffs.size > 0) {
      // Commits and merges show up as task or run events; re-read after the burst. Only the nodes
      // looked at lately are read now; the rest are re-read when picked, showing the old rows meanwhile.
      this.codeTimer ??= setTimeout(() => {
        this.codeTimer = null;
        for (const t of this.data.diffs.keys()) this.codeStale.add(t);
        for (const t of this.codeTasks) void this.loadCode(t);
      }, 500);
    }
    if (e.entity === 'source') {
      // A poll saw something: refresh the PR rows, once per burst.
      this.prTimer ??= setTimeout(() => {
        this.prTimer = null;
        for (const url of this.prUrls) void this.loadPr(url);
      }, DEBOUNCE_MS);
      return;
    }
    const part = PART_OF.get(e.entity);
    if (part === undefined) return;
    // Badges and display state depend on runs and asks too.
    this.dirty.add(part);
    if (part !== 'captain') this.dirty.add('tree');
    // Captain going idle or working is a run event; its header icon reads captain.status.
    if (part === 'runs' && e.entityId === this.data.captain.runId) this.dirty.add('captain');
    if (e.type === 'task.logged' && this.linkTasks.has(e.entityId)) void this.loadLinks(e.entityId);
    this.timer ??= setTimeout(() => {
      this.timer = null;
      const parts = [...this.dirty];
      this.dirty.clear();
      void this.refresh(parts).catch((err: unknown) => {
        this.set({ error: err instanceof Error ? err.message : String(err) });
      });
    }, DEBOUNCE_MS);
  }

  private async refresh(parts: readonly Part[]): Promise<void> {
    const patch: Partial<Data> = {};
    await Promise.all(
      parts.map(async (p) => {
        switch (p) {
          case 'tree': {
            const r = await this.call('task.tree', { depth: 32 });
            patch.nodes = r.nodes;
            patch.deps = r.deps;
            return;
          }
          case 'runs': {
            const [r, c] = await Promise.all([
              this.call('run.list', { limit: 500 }),
              // Usage reports are run events, so Captain's spend refreshes with the runs.
              this.call('run.cost', {}).catch(() => null),
            ]);
            patch.runs = new Map(r.items.map((x) => [x.id, x]));
            patch.captainCost = c?.captain ?? null;
            return;
          }
          case 'asks': {
            const r = await this.call('ask.trees', { routeTo: 'user' });
            patch.askTrees = r.trees;
            patch.asks = [...r.trees.flatMap((t) => t.asks), ...r.loose];
            return;
          }
          case 'captain': {
            const [s, h] = await Promise.all([
              this.call('captain.status', {}),
              this.call('captain.history', { limit: 200 }),
            ]);
            patch.captain = {
              mode: s.mode,
              runId: s.run?.id ?? null,
              model: s.run?.model ?? null,
              lastCheckpointAt: s.lastCheckpointAt,
              state: s.run?.state ?? null,
              ctxPct: s.run?.ctxPct ?? null,
              pendingTurns: s.pendingTurns,
            };
            patch.chat = h.items;
            return;
          }
        }
      }),
    );
    this.set(patch);
  }

  /** Keep a PR row's status fresh (the Links panel asks for every PR it shows). */
  watchPr(url: string): void {
    if (this.prUrls.has(url)) return;
    this.prUrls.add(url);
    void this.loadPr(url);
  }

  /**
   * `u` on a PR row: poll its source now. The poll's events refresh the row; reloading here too
   * covers a poll that saw no change (no event).
   */
  async pollPr(url: string): Promise<void> {
    const s = this.data.prs.get(url);
    if (!s) throw new Error('没有 github-pr 源在跟这个 PR（capi source list）');
    await this.call('source.poll', { source: s.source });
    await this.loadPr(url);
  }

  private async loadPr(url: string): Promise<void> {
    const key = prKey(url);
    if (key === null) return;
    try {
      // github-pr is the only kind in v1; a later kind's items would fail parsePr and read as null.
      const sources = (await this.call('source.list', {})).items;
      let status = null;
      for (const s of sources) {
        const item = await this.call('source.item', { source: s.name, key }).catch(() => null);
        if (item) {
          status = parsePr(s.name, item.snapshot);
          break;
        }
      }
      const prs = new Map(this.data.prs);
      prs.set(url, status);
      this.set({ prs });
    } catch {
      // Dropped connection: the reconnect's refresh brings the panel back and it asks again.
    }
  }

  private async loadLinks(taskId: string): Promise<void> {
    try {
      const r = await this.call('task.history', { id: taskId, limit: 500 });
      const links = new Map(this.data.links);
      links.set(taskId, linksFrom(r.items));
      this.set({ links });
    } catch {
      // A deleted task or a dropped connection: the next event or reconnect reloads it.
    }
  }
}
