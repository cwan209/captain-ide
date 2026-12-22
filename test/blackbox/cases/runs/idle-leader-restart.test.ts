// v0.3.2 check with real Claude: every daemon restart told each idle leader to continue, a turn
// each for nothing (50 turns, $2.38), and Captain's chat waited 11 to 18 s for five of them to
// start. An idle leader with nothing to act on now resumes without a message, after the daemon is
// ready; one that was working, or has news, is still told. And an answer to a question it asked before
// reaches the run that carries it on.
import type { Ask, CaptainMessage, Run, Task } from '@captain/protocol';
import { rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { afterEach, describe, expect, test } from 'vitest';
import { checkInvariants } from '../../invariants.ts';
import { closeAllWorlds, IMPL, realDaemonAvailable, world, type World } from '../../harness.ts';

afterEach(closeAllWorlds);

async function until(what: string, fn: () => Promise<boolean>, ms = 60_000): Promise<void> {
  const end = Date.now() + ms;
  while (!(await fn())) {
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await new Promise((r) => setTimeout(r, 200));
  }
}

const leaders = async (w: World): Promise<Run[]> =>
  (await w.capJson<{ items: Run[] }>`run list --limit 100`).items.filter(
    (r) => r.role === 'leader',
  );
const carriedOn = async (w: World, from: string): Promise<Run | undefined> =>
  (await leaders(w)).find((r) => r.resumedFrom === from);
const inputs = (w: World, text: string): number =>
  w.agentLog().filter((e) => e.t === 'input' && String(e['text']).includes(text)).length;

/** Whether each start of this run got a first message. */
const told = (w: World, run: string): boolean[] =>
  w
    .agentLog()
    .filter((e) => e.t === 'start' && e['runId'] === run)
    .map((e) => (e['args'] as string[]).includes('--'));

/** No session was given up for a fresh one: that loses the leader's conversation. */
const freshStarts = async (w: World): Promise<Ask[]> =>
  (await w.capJson<{ items: Ask[] }>`ask list`).items.filter((a) =>
    a.body.includes('could not resume its session'),
  );

/** A tree whose leader has had its first turn and is idle, and its one subtask. */
async function ledTree(w: World, title: string): Promise<{ child: Task; leader: string }> {
  const { task: root } = await w.capJson<{ task: Task }>`task new ${title} --phase draft`;
  const { task: child } = await w.capJson<{
    task: Task;
  }>`task new ${`${title} part`} --parent ${root.id} --brief ${'b'} --acceptance ${'a'}`;
  await w.capJson`plan approve ${root.id} --expect-version 0`;
  let leader = '';
  await until('a leader', async () => {
    const { task } = await w.capJson<{
      task: Task & { leaderRunId: string | null };
    }>`task get ${root.id}`;
    leader = task.leaderRunId ?? '';
    return leader !== '';
  });
  await w.capJson`wait --any ${leader}:idle --timeout 30s`;
  return { child, leader };
}

/** Lets news that is on its way reach the leaders and their turns end. */
const quiet = () => new Promise((r) => setTimeout(r, 2500));

describe.skipIf(!realDaemonAvailable() || IMPL !== 'rust')(
  'leaders across a daemon restart',
  { timeout: 120_000 },
  () => {
    test('an idle leader is not told to continue, however often the daemon restarts', async () => {
      const w = await world({
        agents: { leader: 'answers-each', worker: 'busy-long' },
        env: { CAPTAIN_SCHEDULER: '1' },
      });
      const { child, leader } = await ledTree(w, 'Cache');
      await quiet();
      const before = inputs(w, 'Captain restarted and your session was resumed');

      let run = leader;
      for (const how of ['stop', 'kill9', 'stop'] as const) {
        await w.daemon[how]();
        await w.daemon.start();
        const next = await carriedOn(w, run);
        expect(next?.id).toBeDefined();
        run = next?.id ?? '';
        await w.capJson`wait --any ${run}:idle --timeout 30s`;
      }
      expect(told(w, run)).toEqual([false]);
      expect(await freshStarts(w)).toEqual([]);
      expect(inputs(w, 'Captain restarted and your session was resumed')).toBe(before);

      // It still leads: a question for it reaches the resumed session.
      await w.capJson`ask create ${'Which store?'} --task-id ${child.id} --route-to ${`leader:${run}`}`;
      await until('the question', () => Promise.resolve(inputs(w, 'Which store?') === 1));
      expect((await checkInvariants(w)).violations).toEqual([]);
    });

    test('restarted again before its process is up, it is still resumed', async () => {
      const w = await world({
        agents: { leader: 'slow-start', worker: 'busy-long' },
        env: { CAPTAIN_SCHEDULER: '1' },
      });
      const { leader } = await ledTree(w, 'Cache');
      const other = await ledTree(w, 'Queue');
      await quiet();
      await w.daemon.stop();
      await w.daemon.start();
      // One is starting and the other still queued.
      const first = await carriedOn(w, leader);
      const second = await carriedOn(w, other.leader);
      expect([first?.state, second?.state]).toContain('queued');
      await w.daemon.stop();
      await w.daemon.start();
      for (const r of [first, second]) {
        const next = await carriedOn(w, r?.id ?? '');
        await w.capJson`wait --any ${next?.id ?? ''}:idle --timeout 40s`;
        expect((await leaders(w)).find((l) => l.id === next?.id)?.state).toBe('idle');
        expect(told(w, next?.id ?? '')).toEqual([false]);
      }
    });

    test('the daemon answers before its idle leaders are up', async () => {
      const w = await world({
        agents: { leader: 'slow-start', worker: 'idle' },
        env: { CAPTAIN_SCHEDULER: '1', CAPTAIN_MAX_WORKERS: '1' },
      });
      for (const t of ['One', 'Two', 'Three']) await ledTree(w, t);
      await quiet();
      await w.daemon.stop();
      await w.daemon.start();
      const up = (await leaders(w)).filter((r) => r.resumedFrom !== null);
      expect(up).toHaveLength(3);
      expect(up.filter((r) => r.state === 'queued').length).toBeGreaterThanOrEqual(2);
      // A message to one that is not up yet waits for it.
      const last = up.find((r) => r.state === 'queued')?.id ?? '';
      await w.capJson`run send ${last} --text ${'how far are you?'}`;
      for (const r of up) await w.capJson`wait --any ${r.id}:idle --timeout 60s`;
      await until('the message', () => Promise.resolve(inputs(w, 'how far are you?') === 1));
      expect(await freshStarts(w)).toEqual([]);
    });

    // Mac mini 12/22: a leader that could not reopen its session took the messages waiting for it along.
    describe('the person writes to a leader that is not up yet', () => {
      /** Two idle leaders after a restart; the one returned is still queued behind the other. */
      async function restarted(w: World, before: (leader: Run) => void): Promise<Run> {
        for (const t of ['One', 'Two']) await ledTree(w, t);
        await quiet();
        for (const l of await leaders(w)) before(l);
        await w.daemon.stop();
        await w.daemon.start();
        const last = (await leaders(w)).find((r) => r.resumedFrom !== null && r.state === 'queued');
        if (last === undefined) throw new Error('no queued leader');
        return last;
      }

      test('its session is gone: the new conversation gets the message', async () => {
        const w = await world({
          agents: { leader: 'slow-start', worker: 'busy-long' },
          env: { CAPTAIN_SCHEDULER: '1' },
        });
        const last = await restarted(w, (l) => {
          rmSync(join(tmpdir(), 'fake-agent-transcripts', `${l.sessionRef ?? ''}.jsonl`));
        });
        await w.capJson`run send ${last.id} --text ${'use tabs, please'}`;
        await until('the message', () => Promise.resolve(inputs(w, 'use tabs, please') === 1));
        const log = w.agentLog();
        const got = log.find(
          (e) => e.t === 'input' && String(e['text']).includes('use tabs, please'),
        );
        const started = log.find((e) => e.t === 'start' && e.pid === got?.pid);
        const fresh = (await leaders(w)).find((r) => r.id === started?.['runId']);
        expect(fresh).toMatchObject({ taskId: last.taskId, resumedFrom: null });
      });

      test('it is stopped first: Captain gets the message', async () => {
        const w = await world({
          agents: { captain: 'captain', leader: 'slow-start', worker: 'busy-long' },
          env: { CAPTAIN_SCHEDULER: '1' },
        });
        const last = await restarted(w, () => undefined);
        await w.capJson`run send ${last.id} --text ${'use tabs, please'}`;
        await w.capJson`run stop ${last.id} --yes`;
        await until('Captain told', async () =>
          (await w.capJson<{ items: CaptainMessage[] }>`captain history`).items.some((m) =>
            m.body.includes('use tabs, please'),
          ),
        );
      });
    });

    test('news the daemon had not passed on yet still wakes the leader', async () => {
      const w = await world({
        agents: { leader: 'answers-each', worker: 'idle' },
        env: { CAPTAIN_SCHEDULER: '1', CAPTAIN_SCHEDULER_SETTLE_MS: '4000' },
      });
      const { child, leader } = await ledTree(w, 'Cache');
      const { task } = await w.capJson<{ task: Task }>`task get ${child.id}`;
      await w.capJson`task set ${child.id} --intent blocked --expect-version ${task.version}`;
      await w.daemon.kill9();
      await w.daemon.start();
      const next = await carriedOn(w, leader);
      await w.capJson`wait --any ${next?.id ?? ''}:idle --timeout 30s`;
      expect(inputs(w, 'Captain restarted and your session was resumed')).toBeGreaterThan(0);
    });

    // Mac mini 12/22: recording the resumed leader changed the task, so handing it over failed on
    // its version, at every restart, and the leader was woken each time to do it itself.
    test('a tree whose last subtask closed right before the restart is verified', async () => {
      const w = await world({
        agents: { leader: 'answers-each', worker: 'idle', verifier: 'busy-long' },
        env: {
          CAPTAIN_SCHEDULER: '1',
          CAPTAIN_AUTO_VERIFY: '1',
          CAPTAIN_SCHEDULER_SETTLE_MS: '1500',
        },
      });
      const { child, leader } = await ledTree(w, 'Cache');
      const { task } = await w.capJson<{ task: Task }>`task get ${child.id}`;
      await w.capJson`task set ${child.id} --intent cancelled --expect-version ${task.version}`;
      await w.daemon.kill9();
      await w.daemon.start();
      const root = child.parentId ?? '';
      const intent = async () => (await w.capJson<{ task: Task }>`task get ${root}`).task.intent;
      await until('the hand-over', async () => (await intent()) === 'verify', 20_000);

      // Restarted while it is checked: that is not the leader's to do again.
      const next = await carriedOn(w, leader);
      await w.capJson`wait --any ${next?.id ?? ''}:idle --timeout 30s`;
      await quiet();
      await w.daemon.stop();
      await w.daemon.start();
      await quiet();
      await quiet();
      expect(await intent()).toBe('verify');
      expect(inputs(w, 'then set it to verify')).toBe(0);
    });

    test('a leader in the middle of a turn is told its step may not have finished', async () => {
      const w = await world({
        agents: { leader: 'busy-long', worker: 'idle' },
        env: { CAPTAIN_SCHEDULER: '1' },
      });
      const { task: root } = await w.capJson<{ task: Task }>`task new ${'Cache'} --phase draft`;
      await w.capJson`task new ${'Part'} --parent ${root.id} --brief ${'b'} --acceptance ${'a'}`;
      await w.capJson`plan approve ${root.id} --expect-version 0`;
      await until('a working leader', async () =>
        (await leaders(w)).some((r) => r.state === 'working'),
      );
      await w.daemon.stop();
      await w.daemon.start();
      await until('the note', () =>
        Promise.resolve(inputs(w, 'Your process was interrupted (Captain restarted)') > 0),
      );
    });

    test("the answer to a leader's question reaches the run that carries it on", async () => {
      const w = await world({
        agents: { leader: 'leader-asks-first', worker: 'busy-long' },
        env: { CAPTAIN_SCHEDULER: '1' },
      });
      const { leader } = await ledTree(w, 'Cache');
      const ask = (await w.capJson<{ items: Ask[] }>`ask list --state open`).items.find(
        (a) => a.runId === leader,
      );
      expect(ask).toBeDefined();
      await w.daemon.stop();
      await w.daemon.start();
      const next = await carriedOn(w, leader);
      await w.capJson`wait --any ${next?.id ?? ''}:idle --timeout 30s`;
      await w.capJson`ask answer ${ask?.id ?? ''} --text ${'Go with SQLite'}`;
      await until('the answer', () => Promise.resolve(inputs(w, 'Go with SQLite') === 1));
    });
  },
);
