import {
  type Event,
  METHODS,
  type MethodName,
  type ParamsOf,
  type ResultOf,
  type Topic,
} from '@captain/protocol';
import type { ClientOptions, Connection } from '@captain/cli';
import { type Data, EMPTY, linksFrom } from './model.ts';

const TOPICS: readonly Topic[] = ['task', 'run', 'ask', 'captain'];
/** Events come in bursts (a run's hooks, a tree materializing); one refetch per burst. */
const DEBOUNCE_MS = 60;
const RECONNECT_MS = 1000;

type Part = 'tree' | 'runs' | 'asks' | 'captain';
const PART_OF = new Map<string, Part>([
  ['task', 'tree'],
  ['run', 'runs'],
  ['ask', 'asks'],
  ['captain', 'captain'],
]);

/**
 * The daemon's state for the views. Simple on purpose: any event of a kind refetches that kind's
 * list (task.tree, run.list, ask.list, captain.history), never patches it by hand, so the TUI can't
 * drift from what the daemon derives (badges, display state).
 */
export class Store {
  data: Data = EMPTY;
  private conn: Connection | null = null;
  private dirty = new Set<Part>();
  private timer: ReturnType<typeof setTimeout> | null = null;
  private linkTasks = new Set<string>();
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
    this.conn?.close();
  }

  async call<M extends MethodName>(method: M, params: ParamsOf<M>): Promise<ResultOf<M>> {
    const conn = this.conn;
    if (!conn) throw new Error('not connected to captaind');
    return METHODS[method].result.parse(await conn.call(method, params, {})) as ResultOf<M>;
  }

  /** Keep this task's links fresh from now on (the task page and Home's selection ask for it). */
  watchLinks(taskId: string): void {
    if (this.linkTasks.has(taskId)) return;
    this.linkTasks.add(taskId);
    void this.loadLinks(taskId);
  }

  private onEvent(e: Event): void {
    const part = PART_OF.get(e.entity);
    if (part === undefined) return;
    // Badges and display state depend on runs and asks too.
    this.dirty.add(part);
    if (part !== 'captain') this.dirty.add('tree');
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
            const r = await this.call('run.list', { limit: 500 });
            patch.runs = new Map(r.items.map((x) => [x.id, x]));
            return;
          }
          case 'asks': {
            const r = await this.call('ask.list', { state: 'open', routeTo: 'user', limit: 500 });
            patch.asks = [...r.items].reverse();
            return;
          }
          case 'captain': {
            const [s, h] = await Promise.all([
              this.call('captain.status', {}),
              this.call('captain.history', { limit: 200 }),
            ]);
            patch.captain = {
              mode: s.mode,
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
