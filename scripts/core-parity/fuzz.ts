// Seeded random operation sequences for the parity check. Each step's params are computed from the
// core's state when it runs (a random existing task, its current version), so most steps do
// something and some fail on purpose (stale versions, cycles, archived parents). The recorded
// params are the resolved values, so the Rust side replays them without this file.
import type { Core } from '../../packages/core/src/index.ts';
import type { Step } from './record.ts';

/** mulberry32: small, seedable, the same on every machine. */
function rng(seed: number): () => number {
  let a = seed >>> 0;
  return () => {
    a = (a + 0x6d2b79f5) >>> 0;
    let t = a;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

interface NodeLite {
  id: string;
  parentId: string | null;
  phase: string;
  version: number;
  archivedAt: string | null;
  option: boolean;
}

export function fuzz(seed: number, steps: number): Step[] {
  const r = rng(seed);
  const pick = <T>(xs: readonly T[]): T | undefined =>
    xs.length === 0 ? undefined : xs[Math.floor(r() * xs.length)];
  const chance = (p: number): boolean => r() < p;
  const words = ['alpha', 'beta', 'gamma', 'delta', 'émoji 🚀', 'naïve', 'x'];
  const text = (): string => `${String(pick(words))} ${String(Math.floor(r() * 100))}`;

  const nodes = (core: Core): NodeLite[] => {
    const all = core.query.tasks.tree({ includeArchived: true, depth: 32 }) as unknown as {
      nodes: NodeLite[];
    };
    // Below the top level too: tree() without rootId returns top-level tasks and their subtrees.
    return all.nodes;
  };
  const anyTask = (core: Core): NodeLite | undefined => pick(nodes(core));
  const missing = 't_00000000000000000000000000000000';
  const runIds = (core: Core): string[] =>
    (core.query.runs.list({ limit: 500 }) as unknown as { items: { id: string }[] }).items.map(
      (x) => x.id,
    );
  const openAsks = (core: Core): string[] =>
    (
      core.query.asks.list({ state: 'open', limit: 500 }) as unknown as { items: { id: string }[] }
    ).items.map((x) => x.id);
  const version = (n: NodeLite): number => (chance(0.1) ? n.version + 1 : n.version);

  const gens: [number, () => Step][] = [
    [
      14,
      () => ({
        op: 'cmd:tasks.create',
        params: (core: Core) => {
          const parent = chance(0.3) ? undefined : anyTask(core);
          return {
            title: text(),
            ...(parent === undefined ? {} : { parentId: parent.id }),
            ...(chance(0.3) ? { brief: text() } : {}),
            ...(chance(0.2) ? { acceptance: text() } : {}),
            ...(chance(0.2) ? { size: pick(['S', 'M', 'L']) } : {}),
            ...(chance(0.25) ? { phase: pick(['draft', 'approved']) } : {}),
            ...(parent !== undefined && chance(0.1) ? { option: true } : {}),
            ...(parent === undefined && chance(0.15) ? { noRepo: true } : {}),
          };
        },
      }),
    ],
    [
      8,
      () => ({
        op: 'cmd:tasks.update',
        params: (core: Core) => {
          const t = anyTask(core);
          const patches = [
            { intent: pick(['todo', 'blocked', 'verify', 'done', 'cancelled']) },
            { title: text() },
            { brief: text(), acceptance: text() },
            { model: chance(0.5) ? null : 'sonnet', effort: 'low' },
            { size: null },
            { repo: 'svc' },
            { noRepo: true },
          ];
          return {
            id: t?.id ?? missing,
            expectVersion: t === undefined ? 0 : version(t),
            patch: pick(patches),
          };
        },
      }),
    ],
    [
      5,
      () => ({
        op: 'cmd:tasks.move',
        params: (core: Core) => {
          const t = anyTask(core);
          const p = chance(0.3) ? undefined : anyTask(core);
          const sib = chance(0.3) ? anyTask(core) : undefined;
          return {
            id: t?.id ?? missing,
            expectVersion: t === undefined ? 0 : version(t),
            newParentId: p?.id ?? null,
            ...(sib === undefined ? {} : { before: sib.id }),
          };
        },
      }),
    ],
    [
      6,
      () => ({
        op: chance(0.75) ? 'cmd:tasks.addDep' : 'cmd:tasks.removeDep',
        params: (core: Core) => ({
          blockerId: anyTask(core)?.id ?? missing,
          blockedId: anyTask(core)?.id ?? missing,
        }),
      }),
    ],
    [
      4,
      () => ({
        op: 'cmd:tasks.log',
        params: (core: Core) => ({
          id: anyTask(core)?.id ?? missing,
          kind: pick(['note', 'evidence']),
          text: text(),
        }),
      }),
    ],
    [
      4,
      () => ({
        op: 'cmd:plans.approve',
        params: (core: Core) => {
          const drafts = nodes(core).filter((n) => n.phase === 'draft');
          const t = pick(drafts) ?? anyTask(core);
          return { id: t?.id ?? missing, expectVersion: t === undefined ? 0 : version(t) };
        },
      }),
    ],
    [
      2,
      () => ({
        op: 'cmd:plans.pick',
        params: (core: Core) => {
          const t = pick(nodes(core).filter((n) => n.option)) ?? anyTask(core);
          return { id: t?.id ?? missing, expectVersion: t === undefined ? 0 : version(t) };
        },
      }),
    ],
    [
      2,
      () => ({
        op: 'cmd:plans.setProse',
        params: (core: Core) => {
          const t = anyTask(core);
          const plan =
            t === undefined
              ? null
              : (core.query.plans.get({ id: t.id }).plan as { version: number } | null);
          return { id: t?.id ?? missing, prose: text(), expectVersion: plan?.version ?? 0 };
        },
      }),
    ],
    [
      2,
      () => ({
        op: chance(0.6) ? 'cmd:tasks.archive' : 'cmd:tasks.unarchive',
        params: (core: Core) => ({
          id: anyTask(core)?.id ?? missing,
          ...(chance(0.5) ? { force: true } : {}),
        }),
      }),
    ],
    [
      1,
      () => ({
        op: 'cmd:tasks.delete',
        params: (core: Core) => ({
          id: anyTask(core)?.id ?? missing,
          ...(chance(0.5) ? { force: true } : {}),
        }),
      }),
    ],
    [
      4,
      () => ({
        op: 'cmd:runs.create',
        params: (core: Core) => {
          const t = anyTask(core);
          return {
            taskId: t?.id ?? missing,
            role: pick(['leader', 'worker', 'verifier']),
            adapter: 'claude-code',
            model: 'opus',
            cwd: '/w',
            sessionRef: chance(0.5) ? 'sess-shared' : null,
            runToken: `tok-${String(Math.floor(r() * 1e9))}-0123456789abcdef`,
            logPath: '/l',
          };
        },
      }),
    ],
    [
      4,
      () => ({
        op: 'cmd:runs.transition',
        params: (core: Core) => ({
          id: pick(runIds(core)) ?? 'r_00000000000000000000000000000000',
          to: pick([
            'starting',
            'working',
            'idle',
            'waiting_permission',
            'stuck',
            'exited',
            'killed',
            'interrupted',
          ]),
          confidence: pick(['certain', 'guessed']),
        }),
      }),
    ],
    [
      2,
      () => ({
        op: 'cmd:runs.usage',
        params: (core: Core) => ({
          id: pick(runIds(core)) ?? 'r_00000000000000000000000000000000',
          costUsd: Math.floor(r() * 400) / 100,
          tokensIn: Math.floor(r() * 1000),
        }),
      }),
    ],
    [
      3,
      () => ({
        op: 'cmd:asks.create',
        params: (core: Core) => {
          const t = chance(0.8) ? anyTask(core) : undefined;
          return {
            body: text(),
            ...(t === undefined ? {} : { taskId: t.id }),
            kind: pick(['question', 'stuck', 'verify_fail', 'event']),
            routeTo: pick(['user', 'captain']),
          };
        },
      }),
    ],
    [
      2,
      () => ({
        op: chance(0.5) ? 'cmd:asks.answer' : 'cmd:asks.dismiss',
        params: (core: Core) => ({
          id: pick(openAsks(core)) ?? 'a_00000000000000000000000000000000',
          text: text(),
        }),
      }),
    ],
    [
      2,
      () => ({
        op: 'cmd:comments.add',
        params: (core: Core) => ({
          taskId: anyTask(core)?.id ?? missing,
          field: 'node',
          body: text(),
        }),
      }),
    ],
    [
      5,
      () =>
        pick<Step>([
          { op: 'q:tasks.tree', params: [{}] },
          { op: 'q:tasks.tree', params: [{ includeArchived: true }] },
          { op: 'q:tasks.nodes' },
          { op: 'q:runs.cost', params: [{}] },
          { op: 'q:asks.trees', params: [{}] },
          { op: 'q:cleanup.pending' },
          { op: 'q:tasks.brief', params: (core: Core) => [{ id: anyTask(core)?.id ?? missing }] },
          { op: 'q:plans.get', params: (core: Core) => [{ id: anyTask(core)?.id ?? missing }] },
          { op: 'q:tasks.get', params: (core: Core) => [{ id: anyTask(core)?.id ?? missing }] },
          { op: 'q:tasks.history', params: (core: Core) => [{ id: anyTask(core)?.id ?? missing }] },
        ]) ?? { op: 'q:tasks.nodes' },
    ],
  ];
  const total = gens.reduce((a, [w]) => a + w, 0);
  const out: Step[] = [];
  for (let i = 0; i < steps; i++) {
    let x = r() * total;
    for (const [w, g] of gens) {
      x -= w;
      if (x < 0) {
        out.push(g());
        break;
      }
    }
  }
  out.push({ op: 'q:tasks.tree', params: [{ includeArchived: true }] });
  out.push({ op: 'q:events.read', params: [{ since: 0, limit: 1000 }] });
  return out;
}
