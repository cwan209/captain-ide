// "No task stands still in silence" (health review 12/22): an approved, unfinished task has an agent
// at work, waits for a free one or for another task, is being checked, or has a card in Needs you.
// Written apart from the daemon's own rule (scheduler/stalled.rs), so one does not hide a gap in the
// other. It asks less: an agent idle at its prompt passes, for a script may simply end there.
import type { Ask, Run, TaskNode } from '@captain/protocol';
import type { World } from './harness.ts';

/** Long enough for the scheduler's settle time and a few agent starts on a loaded machine. */
const PATIENCE_MS = 15_000;

/** Tasks still standing still after a while; nothing when the daemon starts no work by itself. */
export async function stalledTasks(w: World): Promise<string[]> {
  if (w.daemonEnv['CAPTAIN_SCHEDULER'] !== '1') return [];
  const end = Date.now() + PATIENCE_MS;
  for (;;) {
    const found = await look(w);
    if (found.length === 0 || Date.now() > end) return found;
    await new Promise((r) => setTimeout(r, 500));
  }
}

async function look(w: World): Promise<string[]> {
  const nodes = (await w.capJson<{ nodes: TaskNode[] }>`task tree --depth 20`).nodes;
  const runs = (await w.capJson<{ items: Run[] }>`run list --limit 500`).items;
  const asks = (await w.capJson<{ items: Ask[] }>`ask list --state open --limit 500`).items;
  const byId = new Map(nodes.map((n) => [n.id, n]));
  const kids = (id: string) => nodes.filter((n) => n.parentId === id);
  const finished = (n: TaskNode) => n.intent === 'done' || n.intent === 'cancelled';
  const live = (r: Run) => !['exited', 'killed', 'failed', 'interrupted'].includes(r.state);
  const above = (n: TaskNode): TaskNode[] => {
    const p = n.parentId === null ? undefined : byId.get(n.parentId);
    return p ? [p, ...above(p)] : [];
  };
  const tree = (n: TaskNode): TaskNode[] => [n, ...kids(n.id).flatMap(tree)];
  const told = (n: TaskNode) =>
    asks.some(
      (a) =>
        a.routeTo === 'user' &&
        (tree(n).some((t) => t.id === a.taskId) ||
          (a.runId !== null && above(n).some((t) => t.id === a.taskId))),
    );

  const max = Number(w.daemonEnv['CAPTAIN_MAX_WORKERS'] ?? 3);
  const room = runs.filter((r) => live(r) && r.role === 'worker').length < max;
  // Off: the person verifies by hand.
  const checks = w.daemonEnv['CAPTAIN_AUTO_VERIFY'] === '1';
  const out: string[] = [];
  for (const n of nodes) {
    if (n.phase !== 'approved' || n.isOption || (n.intent !== 'todo' && n.intent !== 'verify'))
      continue;
    const up = above(n);
    if (up.some((p) => p.phase !== 'approved' || p.intent === 'blocked' || finished(p))) continue;
    if (!kids(n.id).every(finished) || told(n)) continue;
    // A leader above may be about to do something about it.
    const near = [n.id, ...up.map((p) => p.id)];
    if (runs.some((r) => live(r) && r.taskId !== null && near.includes(r.taskId))) continue;

    const mine = runs
      .filter((r) => r.taskId === n.id && r.role === 'worker')
      .sort((a, b) => (a.createdAt < b.createdAt ? 1 : -1));
    const last = mine[0];
    const what = `task ${n.id} "${n.title}" stands still with no card`;
    if (n.intent === 'verify') {
      if (checks) out.push(`${what}: nobody checks it`);
    } else if (kids(n.id).length > 0) {
      if (checks) out.push(`${what}: its subtasks are finished, it was not checked`);
    } else if (last?.state === 'killed' && last.lastSignal !== 'reconciler:never_started') {
      continue; // someone stopped it
    } else if (last) {
      out.push(`${what}: its last run ${last.id} is ${last.state}`);
    } else if (n.parentId !== null && n.ready && room) {
      out.push(`${what}: ready, never started`);
    }
  }
  return out;
}
