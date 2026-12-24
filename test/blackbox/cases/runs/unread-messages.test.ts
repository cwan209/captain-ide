// 12/22: a message a leader or worker had not read yet (it was still starting, or busy and the
// message sat in Claude's own queue) was gone after a daemon restart, without a word to the person.
// Claude does not bring its queue back on --resume (2.1.356). The run that carries on gets it now,
// once, and what it had read is not sent again.
import type { Run, Task } from '@captain/protocol';
import { rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';

afterEach(closeAllWorlds);

async function until(what: string, fn: () => Promise<boolean>, ms = 40_000): Promise<void> {
  const end = Date.now() + ms;
  while (!(await fn())) {
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await new Promise((r) => setTimeout(r, 200));
  }
}
const quiet = (ms = 2500) => new Promise((r) => setTimeout(r, ms));

/** How often the agent process of this run was given `text`. */
function got(w: World, run: string, text: string): number {
  const log = w.agentLog();
  const pids = log.filter((e) => e.t === 'start' && e['runId'] === run).map((e) => e.pid);
  return log.filter(
    (e) => e.t === 'input' && pids.includes(e.pid) && String(e['text']).includes(text),
  ).length;
}

const runs = async (w: World): Promise<Run[]> =>
  (await w.capJson<{ items: Run[] }>`run list --limit 100`).items;
async function carriedOn(w: World, from: string): Promise<string> {
  let id = '';
  await until('the run that carries on', async () => {
    id = (await runs(w)).find((r) => r.resumedFrom === from)?.id ?? '';
    return id !== '';
  });
  return id;
}
const inState = (w: World, id: string, state: Run['state']) =>
  until(`${id} ${state}`, async () => (await runs(w)).find((r) => r.id === id)?.state === state);

async function worker(w: World): Promise<Run> {
  const { task } = await w.capJson<{ task: Task }>`task new ${'Tidy notes'}`;
  return (await w.capJson<{ run: Run }>`run start ${task.id}`).run;
}

describe.skipIf(!realDaemonAvailable())(
  'messages an agent had not read when the daemon stopped',
  { timeout: 120_000 },
  () => {
    test.each(['stop', 'kill9'] as const)('a busy worker still gets them (%s)', async (how) => {
      const w = await world({ agents: { worker: 'busy-queues-input' } });
      const run = await worker(w);
      await inState(w, run.id, 'working');
      await w.capJson`run send ${run.id} --text ${'再加一行 source: curl'}`;
      await until('it in the queue', () => Promise.resolve(got(w, run.id, 'source: curl') === 1));
      // The box is not empty again (this fake does not redraw it): the daemon holds this one.
      await w.capJson`run send ${run.id} --text ${'and use tabs'}`;
      await quiet(500);
      expect(got(w, run.id, 'use tabs')).toBe(0);

      // Twice: the second restart finds them unread in the resumed run.
      let id: string = run.id;
      for (let i = 0; i < 2; i++) {
        await w.daemon[how]();
        await w.daemon.start();
        id = await carriedOn(w, id);
        await until('the first again', () => Promise.resolve(got(w, id, 'source: curl') === 1));
        await quiet(500);
      }
      await until('both', () => Promise.resolve(got(w, id, 'use tabs') === 1));
      expect(got(w, id, 'source: curl')).toBe(1);
    });

    test('a busy leader still gets a question from a subtask', async () => {
      const w = await world({
        agents: { leader: 'busy-queues-input', worker: 'busy-long' },
        env: { CAPTAIN_SCHEDULER: '1' },
      });
      const { task: root } = await w.capJson<{ task: Task }>`task new ${'Cache'} --phase draft`;
      const { task: child } = await w.capJson<{
        task: Task;
      }>`task new ${'Part'} --parent ${root.id} --brief ${'b'} --acceptance ${'a'}`;
      await w.capJson`plan approve ${root.id} --expect-version 0`;
      // Not the news of its tree, which names the questions still open.
      const question = 'Which store?\n\nAnswer:';
      let leader = '';
      await until('a working leader', async () => {
        leader =
          (await runs(w)).find((r) => r.role === 'leader' && r.state === 'working')?.id ?? '';
        return leader !== '';
      });
      await w.capJson`ask create ${'Which store?'} --task-id ${child.id} --route-to ${`leader:${leader}`}`;
      await until('the question', () => Promise.resolve(got(w, leader, question) === 1));
      await quiet(500);
      await w.daemon.stop();
      await w.daemon.start();
      const next = await carriedOn(w, leader);
      await until('it again', () => Promise.resolve(got(w, next, question) === 1));
      await quiet();
      expect(got(w, next, question)).toBe(1);
    });

    test.each(['stop', 'kill9'] as const)(
      'one that was still starting gets it (%s)',
      async (how) => {
        const w = await world({ agents: { worker: 'slow-start' } });
        const run = await worker(w);
        await w.capJson`run send ${run.id} --text ${'and use tabs'}`;
        expect(got(w, run.id, 'use tabs')).toBe(0);
        await w.daemon[how]();
        await w.daemon.start();
        const all = async () => (await runs(w)).filter((r) => r.taskId === run.taskId);
        await until('the message', async () =>
          (await all()).some((r) => r.id !== run.id && got(w, r.id, 'use tabs') === 1),
        );
      },
    );

    // Exploratory LD94 (12/24): the words were in the first prompt of the new process only.
    test('one that woke an ended agent is not lost while that agent starts', async () => {
      const w = await world({ agents: { worker: 'slow-start' } });
      const run = await worker(w);
      await inState(w, run.id, 'idle');
      await w.capJson`run stop ${run.id} --yes`;
      await inState(w, run.id, 'killed');
      await w.capJson`run send ${run.id} --text ${'and use tabs'}`;
      const woken = await carriedOn(w, run.id);
      expect(got(w, woken, 'use tabs')).toBe(0);
      await w.daemon.kill9();
      await w.daemon.start();
      const next = await carriedOn(w, woken);
      await until('the message', () => Promise.resolve(got(w, next, 'use tabs') === 1));
      await inState(w, next, 'idle');
      await quiet();
      await w.daemon.kill9();
      await w.daemon.start();
      const last = await carriedOn(w, next);
      await inState(w, last, 'idle');
      await quiet();
      expect(got(w, last, 'use tabs')).toBe(0);
    });

    test('its session is gone: the new conversation gets them', async () => {
      const w = await world({ agents: { worker: 'busy-queues-input' } });
      const run = await worker(w);
      await inState(w, run.id, 'working');
      await w.capJson`run send ${run.id} --text ${'and use tabs'}`;
      await until('it in the queue', () => Promise.resolve(got(w, run.id, 'use tabs') === 1));
      const { sessionRef } = (await runs(w)).find((r) => r.id === run.id) ?? {};
      rmSync(join(tmpdir(), 'fake-agent-transcripts', `${sessionRef ?? ''}.jsonl`));
      await w.daemon.stop();
      await w.daemon.start();
      await until('the message', async () =>
        (await runs(w)).some(
          (r) => r.resumedFrom === null && r.id !== run.id && got(w, r.id, 'use tabs') === 1,
        ),
      );
    });

    test('one it had just begun out of its queue is sent again', async () => {
      const w = await world({ agents: { worker: 'captain-long' } });
      const run = await worker(w);
      await inState(w, run.id, 'idle');
      await w.capJson`run send ${run.id} --text ${'take a note'}`;
      await inState(w, run.id, 'working');
      await w.capJson`run send ${run.id} --text ${'write a long story'}`;
      // No hook says that Claude goes on with its queue, so the run reads as idle.
      await inState(w, run.id, 'idle');
      await quiet();
      await w.daemon.stop();
      await w.daemon.start();
      const next = await carriedOn(w, run.id);
      await until('it again', () => Promise.resolve(got(w, next, 'write a long story') === 1));
      expect(got(w, next, 'take a note')).toBe(0);
    });

    test('what it had read is not sent again', async () => {
      const w = await world({ agents: { worker: 'answers-each' } });
      const run = await worker(w);
      await inState(w, run.id, 'idle');
      await w.capJson`run send ${run.id} --text ${'and use tabs'}`;
      await until('the message', () => Promise.resolve(got(w, run.id, 'use tabs') === 1));
      await inState(w, run.id, 'idle');
      await quiet();
      await w.daemon.stop();
      await w.daemon.start();
      const next = await carriedOn(w, run.id);
      await inState(w, next, 'idle');
      await quiet();
      expect(got(w, next, 'use tabs')).toBe(0);
    });

    test('the run that carries on is stopped too: the words go to Quoll', async () => {
      const w = await world({ agents: { captain: 'captain', worker: 'busy-queues-input' } });
      const run = await worker(w);
      await inState(w, run.id, 'working');
      await w.capJson`run send ${run.id} --text ${'and use tabs'}`;
      await until('it in the queue', () => Promise.resolve(got(w, run.id, 'use tabs') === 1));
      await w.daemon.kill9();
      await w.daemon.start();
      const next = await carriedOn(w, run.id);
      await until('it again', () => Promise.resolve(got(w, next, 'use tabs') === 1));
      await w.capJson`run stop ${next} --yes --force`;
      await until('Quoll told', async () =>
        (await w.capJson<{ items: { body: string }[] }>`captain history`).items.some((m) =>
          m.body.includes('and use tabs'),
        ),
      );
    });

    test("the agent's own process dies: Quoll is told what it had not read", async () => {
      const w = await world({ agents: { captain: 'captain-exec', worker: 'busy-queues-input' } });
      const run = await worker(w);
      await inState(w, run.id, 'working');
      await w.capJson`captain send ${`RUN capi run send ${run.id} --text "and use tabs"`}`;
      await until('it in the queue', () => Promise.resolve(got(w, run.id, 'use tabs') === 1));
      await quiet(500);
      const pid = w.agentLog().find((e) => e.t === 'start' && e['runId'] === run.id)?.pid;
      process.kill(pid ?? 0, 'SIGKILL');
      await until('Quoll told', async () =>
        (await w.capJson<{ items: { body: string }[] }>`captain history`).items.some((m) =>
          m.body.includes('This message was sent to the worker of "Tidy notes", but the run ended'),
        ),
      );
    });
  },
);
