// Exploratory tests D12 and D15 (12/22): agents start one after another, and a run stopped (or its task
// cancelled) while it waited its turn got its process all the same: shown as killed, it worked on
// unseen, and it held the start queue for 15 s. A daemon stopping at such a moment could hang for good
// behind an agent let out after the stop began. Rust only: the TS daemon is frozen.
import { spawnSync } from 'node:child_process';
import { mkdtempSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import type { Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import {
  closeAllWorlds,
  FAKE_AGENT,
  realDaemonAvailable,
  world,
  type World,
} from '../../harness.ts';
import { checkInvariants } from '../../invariants.ts';

afterEach(closeAllWorlds);

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

async function until(what: string, fn: () => Promise<boolean>, ms = 30_000): Promise<void> {
  const end = Date.now() + ms;
  while (!(await fn())) {
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await sleep(30);
  }
}

async function newTask(w: World, title: string): Promise<string> {
  const { task } = await w.capJson<{
    task: Task;
  }>`task new ${title} --phase approved --brief ${'b'} --acceptance ${'a'}`;
  return task.id;
}

const runOf = async (w: World, task: string): Promise<Run | undefined> =>
  (await w.capJson<{ items: Run[] }>`run list --task-id ${task}`).items[0];

const processOf = (w: World, run: string) =>
  w.agentLog().filter((e) => e.t === 'start' && e['runId'] === run);

/** An agent program whose sessions come up only once `open` was called. */
function heldBack() {
  const dir = mkdtempSync(join(tmpdir(), 'held-'));
  const gate = join(dir, 'open');
  const entry = join(dir, 'main.ts');
  writeFileSync(
    entry,
    `import { existsSync } from 'node:fs';
while (!existsSync(${JSON.stringify(gate)})) await new Promise((r) => setTimeout(r, 50));
await import(${JSON.stringify(FAKE_AGENT)});
`,
  );
  return {
    entry,
    open: () => {
      writeFileSync(gate, '');
    },
  };
}

const alive = (pid: number): boolean => {
  try {
    process.kill(pid, 0);
    return true;
  } catch {
    return false;
  }
};

describe.skipIf(!realDaemonAvailable())(
  'stopping while an agent starts',
  { timeout: 90_000 },
  () => {
    test.each(['stop', 'cancel', 'delete'] as const)(
      '%s while queued: no process, and the next run is not held up',
      async (how) => {
        // The first one's session does not come up yet; the others wait for it.
        const held = heldBack();
        const w = await world({
          agents: { worker: 'answers-each' },
          env: { CAPTAIN_TEST_FAKE_AGENT: held.entry },
        });
        const ids = [
          await newTask(w, 'First'),
          await newTask(w, 'Halted'),
          await newTask(w, 'Next'),
        ];
        const [first = '', halted = '', next = ''] = ids;
        const starts: Promise<unknown>[] = [];
        for (const id of ids) {
          starts.push(w.cap`run start ${id}`);
          await until(`a run of ${id}`, async () => (await runOf(w, id)) !== undefined);
        }
        const run = await runOf(w, halted);
        expect(run?.state).toBe('queued');
        if (how !== 'cancel') {
          await w.capJson`run stop ${run?.id ?? ''} --yes`;
          // Its row goes too, and the start that still waits finds none.
          if (how === 'delete') await w.capJson`task delete ${halted} --force --yes`;
        } else {
          const { task } = await w.capJson<{ task: Task }>`task get ${halted}`;
          await w.capJson`task set ${halted} --intent cancelled --expect-version ${task.version}`;
          await until('its run to end', async () => (await runOf(w, halted))?.state === 'killed');
        }
        held.open();
        const since = Date.now();
        await Promise.all(starts);
        // A stopped run that still held the queue added 15 s.
        await until(
          'the next run to be up',
          async () => (await runOf(w, next))?.state === 'idle',
          12_000,
        );
        expect(Date.now() - since).toBeLessThan(14_000);
        expect(processOf(w, run?.id ?? '')).toEqual([]);
        if (how !== 'delete') expect((await runOf(w, halted))?.state).toBe('killed');
        expect((await runOf(w, first))?.state).toBe('idle');
        expect((await checkInvariants(w)).violations).toEqual([]);
      },
    );

    test('stopped with its process just up: it is gone when the stop answers', async () => {
      // After the spawn the daemon asks `ps` for the start time, and only then the run's row says
      // that it runs. Slow, as on a busy machine.
      const slow = mkdtempSync(join(tmpdir(), 'slow-ps-'));
      const ps = spawnSync('sh', ['-c', 'command -v ps']).stdout.toString().trim();
      writeFileSync(join(slow, 'ps'), `#!/bin/sh\nsleep 2\nexec ${ps} "$@"\n`, { mode: 0o755 });
      const path = `${slow}:${process.env['PATH'] ?? '/usr/bin:/bin'}`;
      const w = await world({ agents: { worker: 'idle' }, env: { PATH: path } });
      const task = await newTask(w, 'Stopped');
      const start = w.cap`run start ${task}`;
      await until('its process', () => Promise.resolve(w.agentLog().some((e) => e.t === 'start')));
      const run = await runOf(w, task);
      expect(run?.state).toBe('queued');

      await w.capJson`run stop ${run?.id ?? ''} --yes --force`;

      const [agent] = processOf(w, run?.id ?? '');
      expect(alive(agent?.pid ?? 0)).toBe(false);
      expect((await start).code).not.toBe(0);
      expect((await runOf(w, task))?.state).toBe('killed');
      expect((await checkInvariants(w)).violations).toEqual([]);
    });

    test.each([0, 50, 300, 1200])(
      'the daemon stopped %i ms after four starts: it exits and leaves no agent',
      async (ms) => {
        const w = await world({ agents: { worker: 'idle' } });
        const ids = await Promise.all(['A', 'B', 'C', 'D'].map((t) => newTask(w, t)));
        const starts = ids.map((id) => w.cap`run start ${id}`);
        await until('a run', async () => (await runOf(w, ids[0] ?? '')) !== undefined);
        await sleep(ms);
        const pid = w.daemon.pid() ?? 0;
        process.kill(pid, 'SIGTERM');
        await until('the daemon to exit', () => Promise.resolve(!alive(pid)), 10_000);
        await Promise.all(starts);
        const agents = w.agentLog().filter((e) => e.t === 'start');
        await until('its agents to be gone', () =>
          Promise.resolve(agents.every((e) => !alive(e.pid))),
        );
        await w.daemon.stop();
        await w.daemon.start();
      },
    );
  },
);
