// Luke 12/21: "Once a task is marked done, no way to send message to it". A message to an ended run
// resumes its session. The task's state decides what it may do: finished → it only answers, and the
// task stays finished; back in todo → it works again.
import { existsSync, readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import type { Ask, Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { checkInvariants } from '../../invariants.ts';
import { closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';
import {
  approve,
  approvedTree,
  live,
  node,
  setIntent,
  sleep,
  until,
  workers,
} from '../m3/live-tree.ts';

afterEach(closeAllWorlds);

const told = (w: World, task: string): string[] => {
  const f = join(dirname(w.home), 'told', task);
  if (!existsSync(f)) return [];
  return readFileSync(f, 'utf8')
    .split('\n=====\n')
    .filter((s) => s !== '');
};

const heard = (w: World, task: string, n: number) => Promise.resolve(told(w, task).length === n);

const newest = async (w: World, id: string): Promise<Run> => {
  const [r] = await workers(w, id);
  if (!r) throw new Error('no worker');
  return r;
};

/** A task whose worker did a turn and was stopped because the person marked it done. */
async function doneTask(w: World): Promise<{ task: Task; run: Run }> {
  const { task } = await w.capJson<{ task: Task }>`task new ${'Free disk space'}`;
  const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
  await w.capJson`wait --any ${run.id}:idle --timeout 30s`;
  await setIntent(w, task.id, 'done');
  await until('the worker to stop', async () => !live(await newest(w, task.id)));
  return { task, run };
}

describe.skipIf(!realDaemonAvailable())(
  'a message to a finished task',
  { timeout: 120_000 },
  () => {
    test('resumes its session to answer; the task stays done and the session cannot change it', async () => {
      const w = await world({ agents: { worker: 'writes-back' } });
      const { task, run } = await doneTask(w);

      await w.capJson`run send ${run.id} --text ${'清了多少？'}`;
      await until('the answer', () => heard(w, task.id, 2));
      const said = told(w, task.id)[1] ?? '';
      expect(said).toContain('清了多少？');
      expect(said).toContain('read-only');
      expect(said).toMatch(/^write refused/);

      const next = await newest(w, task.id);
      expect(next.resumedFrom).toBe(run.id);
      expect(next.sessionRef).toBe(run.sessionRef);
      expect((await node(w, task.id)).intent).toBe('done');

      // The next one, even to the old run, reaches the same session instead of a second one.
      await w.capJson`wait --any ${next.id}:idle --timeout 30s`;
      await w.capJson`run send ${run.id} --text ${'哪几个目录？'}`;
      await until('the second answer', () => heard(w, task.id, 3));
      expect(await workers(w, task.id)).toHaveLength(2);
      expect((await node(w, task.id)).intent).toBe('done');
      expect((await w.capJson<{ items: Ask[] }>`ask list --state open`).items).toEqual([]);
      await w.cap`run stop ${next.id} --yes`;
      expect((await checkInvariants(w)).violations).toEqual([]);
    });

    test('reopened first: the session works again, and nothing else starts beside it', async () => {
      const w = await world({ agents: { worker: 'writes-back' }, env: { CAPTAIN_SCHEDULER: '1' } });
      const { root, kids } = await approvedTree(w, ['a', 'b']);
      await approve(w, root);
      const a = kids['a']?.id ?? '';
      await until('a to idle', async () => (await workers(w, a))[0]?.state === 'idle');
      const first = await newest(w, a);
      await setIntent(w, a, 'done');
      await until('a to stop', async () => !live(await newest(w, a)));

      // A question first, so a read-only session is up when the task is reopened.
      await w.capJson`run send ${first.id} --text ${'why?'}`;
      await until('the answer', () => heard(w, a, 2));
      await setIntent(w, a, 'todo');
      await w.capJson`run send ${first.id} --text ${'add a flag too'}`;
      await until('the work', () => heard(w, a, 3));
      const said = told(w, a)[2] ?? '';
      expect(said).toMatch(/^write allowed/);
      expect(said).toContain('add a flag too');
      expect(said).toContain('--intent verify');

      // The verifier reads both from the task's history: a question is not a new requirement.
      const { items } = await w.capJson<{ items: { text: string }[] }>`task history ${a}`;
      const notes = items.map((i) => i.text).filter((t) => t.includes('the person typed'));
      expect(notes[0]).toContain('(question about the finished task): why?');
      expect(notes[1]).toContain('(message): add a flag too');

      await sleep(2500);
      const runs = await workers(w, a);
      expect(runs).toHaveLength(3);
      expect(runs.filter(live)).toHaveLength(1);
      expect(runs[0]?.sessionRef).toBe(first.sessionRef);
      expect((await node(w, a)).intent).toBe('todo');
    });

    test('a session that is gone: a new one gets the brief and the message, and no card is left', async () => {
      const w = await world({ agents: { worker: 'writes-back' } });
      const { task, run } = await doneTask(w);
      // Where the fake agent keeps what Claude keeps in ~/.claude/projects.
      w.forgetSession(run.sessionRef ?? '');

      await w.capJson`run send ${run.id} --text ${'清了多少？'}`;
      await until('the answer', () => heard(w, task.id, 2));
      const said = told(w, task.id)[1] ?? '';
      expect(said).toContain('could not be resumed');
      expect(said).toContain('清了多少？');
      expect(said).toMatch(/^write refused/);
      const next = await newest(w, task.id);
      expect(next.sessionRef).not.toBe(run.sessionRef);
      expect((await node(w, task.id)).intent).toBe('done');
      expect((await w.capJson<{ items: Ask[] }>`ask list --state open`).items).toEqual([]);

      // The old run's id still leads to the new conversation, while it is up and once it ended.
      await w.capJson`wait --any ${next.id}:idle --timeout 30s`;
      await w.capJson`run send ${run.id} --text ${'哪几个目录？'}`;
      await until('the second answer', () => heard(w, task.id, 3));
      expect((await newest(w, task.id)).id).toBe(next.id);
      await w.capJson`wait --any ${next.id}:idle --timeout 30s`;
      await w.cap`run stop ${next.id} --yes`;
      await w.capJson`run send ${run.id} --text ${'还有吗？'}`;
      await until('the third answer', () => heard(w, task.id, 4));
      expect((await newest(w, task.id)).sessionRef).toBe(next.sessionRef);
    });

    /** A subtask whose worker did a turn, was stopped by `held`, and is stopped now. */
    async function stoppedKid(held: 'done' | 'cancelled' | 'blocked') {
      // Long enough for the agent to be back before it could be told that its brief changed.
      const env = { CAPTAIN_SCHEDULER: '1', CAPTAIN_TEST_COMMENT_BATCH_MS: '4000' };
      const w = await world({ agents: { worker: 'writes-back' }, env });
      const { root, kids } = await approvedTree(w, ['a', 'b']);
      await approve(w, root);
      const a = kids['a']?.id ?? '';
      await until('a to idle', async () => (await workers(w, a))[0]?.state === 'idle');
      const first = await newest(w, a);
      await setIntent(w, a, held);
      await until('a to stop', async () => !live(await newest(w, a)));
      return { w, a, first };
    }
    const past = async (w: World, id: string) =>
      (await w.capJson<{ items: { text: string }[] }>`task history ${id}`).items.map((i) => i.text);

    test.each(['done', 'cancelled', 'blocked'] as const)(
      '%s, then reopened without a word: its agent goes on in its own conversation',
      async (held) => {
        const { w, a, first } = await stoppedKid(held);
        await w.capJson`task set ${a} --brief ${'count the tabs too'} --expect-version ${(await node(w, a)).version}`;
        await setIntent(w, a, 'todo');
        await until('the work', () => heard(w, a, 2));
        const said = told(w, a)[1] ?? '';
        expect(said).toMatch(/^write allowed/);
        expect(said).toContain('This task is open again');
        expect(said).toContain('count the tabs too');
        expect(said).toContain('--intent verify');
        const next = await newest(w, a);
        expect(next.resumedFrom).toBe(first.id);
        expect(next.sessionRef).toBe(first.sessionRef);
        await sleep(5000);
        // It has the new brief: it is not told again that the brief changed.
        expect(told(w, a)).toHaveLength(2);
        expect(await workers(w, a)).toHaveLength(2);
        expect((await past(w, a)).filter((t) => t.includes('a new agent'))).toEqual([]);
        expect((await checkInvariants(w)).violations).toEqual([]);
      },
    );

    // The app's 「继续」 on such a task sends the same two calls.
    test.each(['done', 'blocked'] as const)(
      'a task of its own, %s, reopened and started by hand: its agent goes on',
      async (held) => {
        const w = await world({ agents: { worker: 'writes-back' } });
        const { task } = await w.capJson<{ task: Task }>`task new ${'Free disk space'}`;
        const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
        await w.capJson`wait --any ${run.id}:idle --timeout 30s`;
        await setIntent(w, task.id, held);
        await until('the worker to stop', async () => !live(await newest(w, task.id)));
        await setIntent(w, task.id, 'todo');
        const { run: next } = await w.capJson<{ run: Run }>`run start ${task.id}`;
        expect(next.sessionRef).toBe(run.sessionRef);
        await until('the work', () => heard(w, task.id, 2));
        expect(told(w, task.id)[1]).toContain('This task is open again');
        // Another model is another agent.
        await setIntent(w, task.id, held);
        await until('the worker to stop', async () => !live(await newest(w, task.id)));
        await setIntent(w, task.id, 'todo');
        const other = await w.capJson<{ run: Run }>`run start ${task.id} --model haiku`;
        expect(other.run.sessionRef).not.toBe(run.sessionRef);
      },
    );

    test('a paused tree goes on: its leader does so in its own conversation', async () => {
      const agents = { worker: 'writes-back', leader: 'writes-back' };
      const w = await world({ agents, env: { CAPTAIN_SCHEDULER: '1' } });
      const { root } = await approvedTree(w, ['a', 'b']);
      await approve(w, root);
      const leaders = async () =>
        (await w.capJson<{ items: Run[] }>`run list --task-id ${root.id}`).items.filter(
          (r) => r.role === 'leader',
        );
      await until('the leader to idle', async () => (await leaders())[0]?.state === 'idle');
      const [first] = await leaders();
      const before = told(w, root.id).length;
      await setIntent(w, root.id, 'blocked');
      await until('the leader to stop', async () => !(await leaders()).some(live));
      await setIntent(w, root.id, 'todo');
      await until('the leader to be told', () => heard(w, root.id, before + 1));
      const said = told(w, root.id).at(-1) ?? '';
      expect(said).toMatch(/^write allowed/);
      expect(said).toContain('You lead it again');
      expect(said).toContain('## Reopened');
      await sleep(2000);
      const all = await leaders();
      expect(all).toHaveLength(2);
      expect(all.map((r) => r.sessionRef)).toEqual([first?.sessionRef, first?.sessionRef]);
      expect((await node(w, root.id)).leaderRunId).toBe(all.find(live)?.id);
      expect((await checkInvariants(w)).violations).toEqual([]);
    });

    test('reopened, its session gone: a new agent works on it, and the task says so', async () => {
      const { w, a, first } = await stoppedKid('done');
      w.forgetSession(first.sessionRef ?? '');
      await setIntent(w, a, 'todo');
      await until('the work', () => heard(w, a, 2));
      const said = told(w, a)[1] ?? '';
      expect(said).toMatch(/^write allowed/);
      expect(said).toContain('could not be resumed');
      expect(said).toContain('This task is open again');
      expect((await newest(w, a)).sessionRef).not.toBe(first.sessionRef);
      await until('the note', async () =>
        (await past(w, a)).some((t) => t.includes('a new agent')),
      );
      expect((await w.capJson<{ items: Ask[] }>`ask list --state open`).items).toEqual([]);
    });

    test('reopened long before the message: it reaches the worker the scheduler started', async () => {
      const w = await world({ agents: { worker: 'writes-back' }, env: { CAPTAIN_SCHEDULER: '1' } });
      const { root, kids } = await approvedTree(w, ['a', 'b']);
      await approve(w, root);
      const a = kids['a']?.id ?? '';
      await until('a to idle', async () => (await workers(w, a))[0]?.state === 'idle');
      const first = await newest(w, a);
      await setIntent(w, a, 'done');
      await until('a to stop', async () => !live(await newest(w, a)));
      await setIntent(w, a, 'todo');
      await until('a second worker', async () => (await workers(w, a)).length === 2);

      await w.capJson`run send ${first.id} --text ${'add a flag too'}`;
      await until('the work', () =>
        Promise.resolve(told(w, a).some((s) => s.includes('add a flag too'))),
      );
      expect(await workers(w, a)).toHaveLength(2);
    });

    test('a finished tree’s leader answers and is not stopped; reopened, it is not verified at once', async () => {
      const w = await world({
        agents: { worker: 'writes-back', leader: 'writes-back' },
        env: { CAPTAIN_SCHEDULER: '1' },
      });
      const { root, kids } = await approvedTree(w, ['a']);
      await approve(w, root);
      await until('a leader', async () => (await node(w, root.id)).leaderRunId !== null);
      const leader = (await node(w, root.id)).leaderRunId ?? '';
      await w.capJson`wait --any ${leader}:idle --timeout 30s`;
      const a = kids['a']?.id ?? '';
      await until('a to idle', async () => (await workers(w, a))[0]?.state === 'idle');
      await setIntent(w, a, 'done');
      await setIntent(w, root.id, 'done');
      const state = async (id: string) => (await w.capJson<{ run: Run }>`run get ${id}`).run.state;
      await until('the leader to stop', async () => (await state(leader)) === 'exited');

      const before = told(w, root.id).length;
      await w.capJson`run send ${leader} --text ${'what changed?'}`;
      await until('the answer', () => heard(w, root.id, before + 1));
      await sleep(2000);
      const answering = (await node(w, root.id)).leaderRunId ?? '';
      expect(answering).not.toBe(leader);
      expect(await state(answering)).toBe('idle');

      await setIntent(w, root.id, 'todo');
      await w.capJson`run send ${answering} --text ${'one more thing'}`;
      await until('the work', () => heard(w, root.id, before + 2));
      expect(told(w, root.id).at(-1)).toMatch(/^write allowed/);
      await sleep(2000);
      expect((await node(w, root.id)).intent).toBe('todo');
      const up = (await w.capJson<{ items: Run[] }>`run list --live`).items;
      expect(up.map((r) => `${r.role} ${r.state} ${r.taskId}`)).toEqual([`leader idle ${root.id}`]);
    });
  },
);
