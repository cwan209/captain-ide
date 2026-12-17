import {
  CaptainError,
  RunSchema,
  TaskSchema,
  type Event,
  type ParsedParamsOf,
  type ResultOf,
  type TaskDep,
  type TaskId,
  type TaskNode,
  type VerdictBrief,
  VerdictBriefSchema,
} from '@captain/protocol';
import type { Db } from '../../db/types.ts';
import { readEvents } from '../../events/read.ts';
import { asRecord, resolveId } from '../../sql.ts';
import { deriveNodes, type DeriveInput, type RunBrief } from './derive.ts';
import { allDeps, allTasks } from './rows.ts';
import { SESSION_COSTS } from '../runs/queries.ts';
import { list as listComments } from '../comments/queries.ts';

export function deriveInput(db: Db): DeriveInput {
  const currentRun = new Map<TaskId, RunBrief>();
  const runRows = db
    .prepare(
      `SELECT r.task_id, r.id, r.state FROM runs r
       WHERE r.task_id IS NOT NULL AND r.role <> 'verifier'
         AND r.id = (SELECT max(id) FROM runs x WHERE x.task_id = r.task_id AND x.role <> 'verifier')`,
    )
    .all();
  for (const raw of runRows) {
    const r = asRecord(raw);
    currentRun.set(TaskSchema.shape.id.parse(r['task_id']), {
      id: RunSchema.shape.id.parse(r['id']),
      state: RunSchema.shape.state.parse(r['state']),
    });
  }
  const userAsks = new Map<TaskId, number>();
  const askRows = db
    .prepare(
      `SELECT task_id, count(*) AS n FROM asks
       WHERE state = 'open' AND route_to = 'user' AND task_id IS NOT NULL GROUP BY task_id`,
    )
    .all();
  for (const raw of askRows) {
    const r = asRecord(raw);
    if (typeof r['n'] === 'number') userAsks.set(TaskSchema.shape.id.parse(r['task_id']), r['n']);
  }
  const runCost = new Map<TaskId, { usd: number; estimate: boolean }>();
  const costRows = db
    .prepare(
      `SELECT task_id, sum(usd) AS usd, max(est) AS est FROM (${SESSION_COSTS})
       WHERE task_id IS NOT NULL GROUP BY task_id`,
    )
    .all();
  for (const raw of costRows) {
    const r = asRecord(raw);
    if (typeof r['usd'] === 'number') {
      runCost.set(TaskSchema.shape.id.parse(r['task_id']), {
        usd: r['usd'],
        estimate: r['est'] === 1,
      });
    }
  }
  return {
    tasks: allTasks(db),
    deps: allDeps(db),
    currentRun,
    userAsks,
    runCost,
    verdicts: newestVerdicts(db),
  };
}

/** The newest verdict per task (a cross-verify panel's last word, when verifiers disagree). */
function newestVerdicts(db: Db): Map<TaskId, VerdictBrief> {
  const out = new Map<TaskId, VerdictBrief>();
  // Oldest first, so the newest write per task wins.
  const rows = db
    .prepare(
      'SELECT task_id, stage, result, passed, total, created_at FROM verdicts ORDER BY created_at, id',
    )
    .all();
  for (const raw of rows) {
    const r = asRecord(raw);
    out.set(
      TaskSchema.shape.id.parse(r['task_id']),
      VerdictBriefSchema.parse({
        stage: r['stage'],
        result: r['result'],
        passed: r['passed'],
        total: r['total'],
        createdAt: r['created_at'],
      }),
    );
  }
  return out;
}

/** Personal scale (hundreds of tasks): derive the whole forest per read; cache when a profile says so. */
export function nodes(db: Db): Map<TaskId, TaskNode> {
  return deriveNodes(deriveInput(db));
}

export function get(db: Db, p: ParsedParamsOf<'task.get'>): ResultOf<'task.get'> {
  const id = resolveId(db, 'task', p.id);
  const all = nodes(db);
  const task = all.get(TaskSchema.shape.id.parse(id));
  if (task === undefined) throw new CaptainError('not_found', `no task ${id}`);
  const deps = allDeps(db);
  return {
    task,
    blockers: deps.filter((d) => d.blockedId === task.id).map((d) => d.blockerId),
    blocks: deps.filter((d) => d.blockerId === task.id).map((d) => d.blockedId),
  };
}

/**
 * Without rootId: the home page, top-level tasks only (depth 0) unless depth says otherwise.
 * With rootId: that task and its descendants (all of them unless depth limits it).
 * Pre-order by sibling order, so a client can indent without sorting. Deps are those among the nodes.
 */
export function tree(db: Db, p: ParsedParamsOf<'task.tree'>): ResultOf<'task.tree'> {
  const all = nodes(db);
  const includeArchived = p.includeArchived === true;
  const kids = new Map<TaskId | null, TaskNode[]>();
  for (const n of all.values()) {
    const list = kids.get(n.parentId);
    if (list === undefined) kids.set(n.parentId, [n]);
    else list.push(n);
  }
  for (const list of kids.values()) list.sort((a, b) => a.ord - b.ord || cmp(a.id, b.id));

  const out: TaskNode[] = [];
  const walk = (n: TaskNode, depth: number, maxDepth: number) => {
    if (!includeArchived && n.archivedAt !== null) return;
    out.push(n);
    if (depth >= maxDepth) return;
    for (const c of kids.get(n.id) ?? []) walk(c, depth + 1, maxDepth);
  };
  if (p.rootId === undefined) {
    for (const top of kids.get(null) ?? []) walk(top, 0, p.depth ?? 0);
  } else {
    const root = all.get(TaskSchema.shape.id.parse(resolveId(db, 'task', p.rootId)));
    if (root === undefined) throw new CaptainError('not_found', `no task ${p.rootId}`);
    // Asking for an archived root by id is an explicit request to see it.
    out.push(root);
    if ((p.depth ?? Infinity) > 0) {
      for (const c of kids.get(root.id) ?? []) walk(c, 1, p.depth ?? Infinity);
    }
  }
  const ids = new Set(out.map((n) => n.id));
  const deps: TaskDep[] = allDeps(db).filter((d) => ids.has(d.blockerId) && ids.has(d.blockedId));
  return { nodes: out, deps };
}

/** Longest stretch of a parent's brief quoted into a child's: context, not a second copy of the plan. */
const PARENT_BRIEF_MAX = 1500;

/**
 * The brief an agent starts from (§13): the task itself, then just enough of the tree around it to
 * act alone: the path from the top, the parent's brief, what it waits on, its siblings and children.
 * Markdown, because both people and agents read it.
 */
export function brief(db: Db, p: ParsedParamsOf<'task.brief'>): ResultOf<'task.brief'> {
  const all = nodes(db);
  const task = all.get(TaskSchema.shape.id.parse(resolveId(db, 'task', p.id)));
  if (task === undefined) throw new CaptainError('not_found', `no task ${p.id}`);
  const line = (n: TaskNode) => `- ${n.title} (${n.id}, ${n.displayState})`;
  const live = (n: TaskNode) => n.archivedAt === null;
  const byOrd = (a: TaskNode, b: TaskNode) => a.ord - b.ord || cmp(a.id, b.id);

  const out: string[] = [`# ${task.title}`];
  if (task.brief.trim() !== '') out.push(task.brief.trim());
  if (task.acceptance.trim() !== '') out.push(`## Done when\n\n${task.acceptance.trim()}`);

  const path: TaskNode[] = [];
  for (let at = task.parentId; at !== null;) {
    const n = all.get(at);
    if (n === undefined || path.includes(n)) break;
    path.unshift(n);
    at = n.parentId;
  }
  const parent = path.at(-1);
  if (parent !== undefined) {
    const where = [`Part of: ${[...path.map((n) => n.title), task.title].join(' › ')}`];
    const pb = parent.brief.trim();
    if (pb !== '') {
      const cut = pb.length > PARENT_BRIEF_MAX ? `${pb.slice(0, PARENT_BRIEF_MAX)}…` : pb;
      where.push(`Parent's brief:\n\n${cut.replace(/^/gm, '> ')}`);
    }
    out.push(`## Where this sits\n\n${where.join('\n\n')}`);
  }

  const deps = allDeps(db);
  const blockers = deps
    .filter((d) => d.blockedId === task.id)
    .map((d) => all.get(d.blockerId))
    .filter((n): n is TaskNode => n !== undefined && live(n));
  if (blockers.length > 0) out.push(`## Waits on\n\n${blockers.map(line).join('\n')}`);

  const siblings = [...all.values()]
    .filter((n) => n.parentId === task.parentId && n.id !== task.id && live(n))
    .sort(byOrd);
  if (parent !== undefined && siblings.length > 0) {
    out.push(`## Sibling tasks (others do these)\n\n${siblings.map(line).join('\n')}`);
  }
  const children = [...all.values()].filter((n) => n.parentId === task.id && live(n)).sort(byOrd);
  if (children.length > 0) out.push(`## Subtasks\n\n${children.map(line).join('\n')}`);

  // Open review comments travel with the task: approving a plan leaves them for its agent (§5.5).
  const open = listComments(db, { taskId: task.id, state: 'open' });
  if (open.length > 0) {
    const thread = (t: (typeof open)[number]) => {
      const on = t.field === 'node' ? 'the task' : `${t.field}: "${t.quote}"`;
      const said = t.comments.map((c) => `  - ${c.author}: ${c.body.replace(/\n/g, ' ')}`);
      return [`- ${t.id} on ${on}`, ...said].join('\n');
    };
    out.push(
      `## Open comments\n\nAddress each, then \`capi comment reply <id> --body "..."\` and \`capi comment resolve <id>\`.\n\n${open.map(thread).join('\n')}`,
    );
  }

  return { brief: out.join('\n\n') };
}

export function history(db: Db, p: ParsedParamsOf<'task.history'>): ResultOf<'task.history'> {
  const id = resolveId(db, 'task', p.id);
  const limit = p.limit ?? 100;
  const since = p.cursor === undefined ? 0 : parseCursor(p.cursor);
  const events = readEvents(db, { since, limit: limit + 1, entity: 'task', entityId: id });
  const page = events.slice(0, limit);
  return {
    items: page.map((e) => ({
      seq: e.seq,
      ts: e.ts,
      actor: e.actor,
      type: e.type,
      text: describe(e),
    })),
    nextCursor: events.length > limit ? String(page.at(-1)?.seq ?? since) : null,
  };
}

function parseCursor(cursor: string): number {
  const n = Number(cursor);
  if (!Number.isInteger(n) || n < 0) throw new CaptainError('validation', 'bad cursor');
  return n;
}

const cmp = (a: string, b: string) => (a < b ? -1 : a > b ? 1 : 0);

/** One line per event for humans and agents; the full payload is in `capi events tail`. */
function describe(e: Event): string {
  const p = e.payload;
  if (e.type === 'task.created') return `created "${String(asRecord(p['task'])['title'])}"`;
  if (e.type === 'task.logged') return `${String(p['kind'])}: ${String(p['text'])}`;
  if (e.type === 'task.updated' || e.type === 'task.moved') {
    const before = asRecord(p['before']);
    const after = asRecord(p['after']);
    return Object.keys(after)
      .filter((k) => k !== 'version' && k !== 'updatedAt')
      .map((k) => `${k}: ${short(before[k])} → ${short(after[k])}`)
      .join('; ');
  }
  if (e.type === 'task.deps_changed') {
    const added = p['added'];
    const dep = asRecord(added ?? p['removed']);
    return `${added === undefined ? 'unblocked by' : 'blocked by'} ${String(dep['blockerId'])}`;
  }
  if (e.type === 'task.archived') return 'archived';
  if (e.type === 'task.unarchived') return 'unarchived';
  if (e.type === 'plan.picked') {
    const dropped = Array.isArray(p['dropped']) ? p['dropped'].length : 0;
    return `picked option "${String(p['title'])}" (${dropped} other option(s) archived)`;
  }
  return e.type;
}

function short(v: unknown): string {
  const s = typeof v === 'string' ? v : JSON.stringify(v);
  return s.length > 60 ? `${s.slice(0, 57)}…` : s;
}
