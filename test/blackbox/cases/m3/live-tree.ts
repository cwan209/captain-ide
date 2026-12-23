// Helpers for the live-tree cases: an approved tree whose workers (fake `gated-task`) hold their turn
// until the test opens their gate, so the tree can be changed while they work.
import { mkdirSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import type { Run, Task } from '@captain/protocol';
import { world, type World } from '../../harness.ts';

export interface Node extends Task {
  currentRunId: string | null;
  ready: boolean;
}

export async function until(what: string, fn: () => Promise<boolean>, ms = 30_000): Promise<void> {
  const end = Date.now() + ms;
  while (!(await fn())) {
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await new Promise((r) => setTimeout(r, 200));
  }
}

export const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

export const node = async (w: World, id: string) =>
  (await w.capJson<{ task: Node }>`task get ${id}`).task;

export const workers = async (w: World, id: string) =>
  (await w.capJson<{ items: Run[] }>`run list --limit 200`).items.filter(
    (r) => r.taskId === id && r.role === 'worker',
  );

const ENDED = ['exited', 'killed', 'failed', 'interrupted'];
export const live = (r: Run) => !ENDED.includes(r.state);

/** A worker of this task is mid-turn. */
export const working = async (w: World, id: string) =>
  (await workers(w, id)).some((r) => r.state === 'working');

/** Let the task's worker finish: it hands the task to verification. */
export function release(w: World, id: string): void {
  const gates = join(dirname(w.home), 'gates');
  mkdirSync(gates, { recursive: true });
  writeFileSync(join(gates, id), '');
}

export async function setIntent(w: World, id: string, intent: string): Promise<void> {
  const t = await node(w, id);
  await w.capJson`task set ${id} --intent ${intent} --expect-version ${t.version}`;
}

/** Release the worker and play the person who marks its work done. */
export async function finish(w: World, id: string): Promise<void> {
  release(w, id);
  await until(`${id} in verify`, async () => (await node(w, id)).intent === 'verify');
  await setIntent(w, id, 'done');
}

export async function child(w: World, parent: string, title: string, extra: string[] = []) {
  const res = await w.capArgv(
    [
      'task',
      'new',
      title,
      '--parent',
      parent,
      '--brief',
      'do it',
      '--acceptance',
      'it is done',
      '--json',
    ].concat(extra),
  );
  if (res.code !== 0) throw new Error(`task new ${title}: ${res.stdout}${res.stderr}`);
  return (JSON.parse(res.stdout) as { data: { task: Task } }).data.task;
}

/** A world with the scheduler on, gated workers and an idle leader. */
export const liveWorld = (maxWorkers: number, env: Record<string, string> = {}) =>
  world({
    agents: { worker: 'gated-task', leader: 'idle', verifier: 'verify-pass' },
    env: { CAPTAIN_SCHEDULER: '1', CAPTAIN_MAX_WORKERS: String(maxWorkers), ...env },
  });

/** A draft root with these children, approved. */
export async function approvedTree(w: World, titles: string[]) {
  const { task: root } = await w.capJson<{ task: Task }>`task new ${'Root'} --phase draft`;
  const kids: Record<string, Task> = {};
  for (const t of titles) kids[t] = await child(w, root.id, t);
  return { root, kids };
}

export async function approve(w: World, root: Task): Promise<void> {
  await w.capJson`plan approve ${root.id} --expect-version ${(await node(w, root.id)).version}`;
}
