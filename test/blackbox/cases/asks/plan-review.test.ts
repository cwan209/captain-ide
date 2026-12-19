// Draft trees in Needs you: a top-level draft gets a plan_review ask; answering it sends the plan back
// to Captain with the note; a later change files a fresh review; approving or cancelling closes it.
import type { Ask, CaptainMessage, Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import {
  asCaptain,
  closeAllWorlds,
  IMPL,
  realDaemonAvailable,
  world,
  type World,
} from '../../harness.ts';

afterEach(closeAllWorlds);

async function reviews(w: World, taskId: string): Promise<Ask[]> {
  const { items } = await w.capJson<{ items: Ask[] }>`ask list --task-id ${taskId}`;
  return items.filter((a) => a.kind === 'plan_review');
}

async function until<T>(fn: () => Promise<T | undefined>, what: string, ms = 20_000): Promise<T> {
  const end = Date.now() + ms;
  for (;;) {
    const v = await fn();
    if (v !== undefined) return v;
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await new Promise((r) => setTimeout(r, 200));
  }
}

const openReview = (w: World, taskId: string) =>
  until(async () => (await reviews(w, taskId)).find((a) => a.state === 'open'), 'an open review');

describe.skipIf(!realDaemonAvailable())('asks: plan review', { timeout: 90_000 }, () => {
  test('draft tree → review in Needs you → send back reaches Captain → change re-files → approve closes', async () => {
    const w = await world({ agents: { captain: 'captain-exec' } });
    // Captain drafts it: a plan the person drafted has no Captain to send it back to.
    await asCaptain(
      w,
      'R=$(capi task new "Ship login" --json | node "$FAKE_AGENT_DIR/jget.ts" data.task.id) && capi task new API --parent "$R" --brief "Add /login" --acceptance "200 on good creds" --json && capi plan prose "$R" --prose "API first." --expect-version 0 --json && capi plan submit "$R" --note "look at the API" --json',
    );
    const top = (await w.capJson<{ nodes: Task[] }>`task tree --depth 1`).nodes;
    const root = top.find((t) => t.title === 'Ship login');
    const kid = top.find((t) => t.title === 'API');
    if (root === undefined || kid === undefined) throw new Error('Captain built no tree');

    // Captain said when it was ready (building a tree files nothing: plan-reviews unit test).
    const first = await openReview(w, root.id);
    expect(first).toMatchObject({ routeTo: 'user', author: 'captain', taskId: root.id });
    expect(first.body).toContain('look at the API');
    expect(first.body).toContain('Ship login');
    // One review per tree, however many tasks it has.
    expect(await reviews(w, root.id)).toHaveLength(1);
    const { items: userAsks } = await w.capJson<{
      items: Ask[];
    }>`ask list --state open --route-to user`;
    expect(userAsks.map((a) => a.id)).toContain(first.id);

    // Send back: the note goes to Captain in a daemon message (#194: not dressed up as typed by the
    // person, so the dock folds it); the tree stays a draft.
    await w.capJson`ask answer ${first.id} --text ${'split API into two steps'}`;
    await until(async () => {
      const { items } = await w.capJson<{ items: CaptainMessage[] }>`captain history`;
      return items.find(
        (m) =>
          m.origin === 'system' &&
          m.body.includes('[plan sent back]') &&
          m.body.includes('split API into two steps'),
      );
    }, 'the note at Captain');
    // Once, as a send back; not again as a generic answer.
    const { items: told } = await w.capJson<{ items: CaptainMessage[] }>`captain history`;
    expect(told.filter((m) => m.body.includes('split API into two steps'))).toHaveLength(1);
    const { task: still } = await w.capJson<{ task: Task }>`task get ${root.id}`;
    expect(still.phase).toBe('draft');
    // No new review until the plan changes.
    await new Promise((r) => setTimeout(r, 1500));
    expect((await reviews(w, root.id)).filter((a) => a.state === 'open')).toEqual([]);

    await w.capJson`task set ${kid.id} --brief ${'Add /login and /logout'} --expect-version ${kid.version}`;
    await w.capJson`plan submit ${root.id}`;
    const second = await openReview(w, root.id);
    expect(second.id).not.toBe(first.id);

    await w.capJson`plan approve ${root.id} --expect-version ${still.version}`;
    const closed = await until(
      async () => (await reviews(w, root.id)).find((a) => a.id === second.id && a.state !== 'open'),
      'the review closed',
    );
    expect(closed).toMatchObject({ state: 'answered', answer: 'approved' });
  });

  test('a draft split under an approved task is reviewed on its top-level task', async () => {
    const w = await world();
    const { task: top } = await w.capJson<{ task: Task }>`task new ${'Fix login'}`;
    await new Promise((r) => setTimeout(r, 800));
    expect(await reviews(w, top.id)).toEqual([]);
    await w.capJson`task new ${'Reproduce'} --parent ${top.id} --phase draft --brief ${'b'} --acceptance ${'a'}`;
    await w.capJson`plan submit ${top.id}`;
    const open = await openReview(w, top.id);
    await w.capJson`plan approve ${top.id} --expect-version ${top.version}`;
    const closed = await until(
      async () => (await reviews(w, top.id)).find((a) => a.id === open.id && a.state !== 'open'),
      'the review closed',
    );
    expect(closed).toMatchObject({ state: 'answered', answer: 'approved' });
  });

  test('an approved top-level task gets no review; cancelling a draft dismisses its review', async () => {
    const w = await world();
    const { task: card } = await w.capJson<{ task: Task }>`task new ${'Fix typo'}`;
    const { task: draft } = await w.capJson<{
      task: Task;
    }>`task new ${'Big refactor'} --phase draft`;
    await w.capJson`plan submit ${draft.id}`;
    const open = await openReview(w, draft.id);
    const refused = await w.cap`plan submit ${card.id} --json`;
    expect(refused.envelope).toMatchObject({ ok: false, error: { code: 'validation' } });
    expect(await reviews(w, card.id)).toEqual([]);

    await w.capJson`task set ${draft.id} --intent cancelled --expect-version ${draft.version}`;
    const gone = await until(
      async () => (await reviews(w, draft.id)).find((a) => a.id === open.id && a.state !== 'open'),
      'the review dismissed',
    );
    expect(gone.state).toBe('dismissed');
  });

  test('a dismissed review stays closed across a restart while the plan is unchanged', async () => {
    const w = await world();
    const { task } = await w.capJson<{
      task: Task;
    }>`task new ${'Draft before restart'} --phase draft`;
    await w.capJson`plan submit ${task.id}`;
    const first = await openReview(w, task.id);
    await w.capJson`ask dismiss ${first.id}`;
    await w.daemon.kill9();
    await w.daemon.start();
    // Dismissed and unchanged since: a restart must not bring it back.
    await new Promise((r) => setTimeout(r, 1500));
    expect((await reviews(w, task.id)).filter((a) => a.state === 'open')).toEqual([]);
  });

  test('a Captain turn that ends without submitting files the review as a net', async () => {
    const w = await world({ agents: { captain: 'captain-exec' } });
    // Captain's turn builds a draft and ends without `plan submit`.
    await asCaptain(w, 'capi task new "Forgot to submit" --json');
    const task = (await w.capJson<{ nodes: Task[] }>`task tree`).nodes.find(
      (t) => t.title === 'Forgot to submit',
    );
    if (task === undefined) throw new Error('Captain built no tree');
    const review = await openReview(w, task.id);
    expect(review.author).toBe('system');
  });

  test("the person's own draft: reviewed when they submit it, approve only, never sent to Captain", async () => {
    const w = await world({ agents: { captain: 'idle' } });
    const { task } = await w.capJson<{ task: Task }>`task new ${'Mine'} --phase draft`;
    await w.capJson`task new ${'Step'} --parent ${task.id} --brief ${'b'} --acceptance ${'a'}`;
    // Captain's turn ending is no reason to file it.
    await w.capJson`captain send ${'hello'}`;
    await new Promise((r) => setTimeout(r, 1500));
    expect(await reviews(w, task.id)).toEqual([]);
    await w.capJson`plan submit ${task.id}`;
    const review = await openReview(w, task.id);
    expect(review.body).not.toContain('Send it back to Captain');
    await w.capJson`ask answer ${review.id} --text ${'meh'}`;
    await new Promise((r) => setTimeout(r, 1500));
    const { items } = await w.capJson<{ items: CaptainMessage[] }>`captain history`;
    expect(items.some((m) => m.body.includes('[plan sent back]'))).toBe(false);
  });

  // Audit 12/19: a keyed resubmission with a new note ran two commands under one key, and the
  // second was refused as "a different call" after the first had dismissed the open review.
  // Rust daemon only: the TS packages are frozen.
  test.skipIf(IMPL !== 'rust')(
    'a keyed resubmission with a new note succeeds once and replays the same review',
    async () => {
      const w = await world();
      const { task } = await w.capJson<{ task: Task }>`task new ${'Keyed'} --phase draft`;
      await w.capJson`task new ${'Step'} --parent ${task.id} --brief ${'b'} --acceptance ${'a'}`;
      await w.capJson`plan submit ${task.id}`;
      const first = await openReview(w, task.id);
      const submit = () =>
        w.capJson<{ ask: Ask }>`plan submit ${task.id} --note ${'finer'} --idempotency-key k1`;
      const a = (await submit()).ask;
      const b = (await submit()).ask;
      expect(a.id).not.toBe(first.id);
      expect(b.id).toBe(a.id);
      expect(a.body).toContain('finer');
      const states = (await reviews(w, task.id)).map((r) => [r.id, r.state]);
      expect(states).toEqual(
        expect.arrayContaining([
          [first.id, 'dismissed'],
          [a.id, 'open'],
        ]),
      );
      expect(states).toHaveLength(2);
    },
  );

  test("a leader's question asking to approve a draft is answered once the person approves it", async () => {
    const w = await world({ agents: { leader: 'leader-asks-approval' } });
    const { task: root } = await w.capJson<{ task: Task }>`task new ${'Ship search'}`;
    const { task: fix } = await w.capJson<{
      task: Task;
    }>`task new ${'Fix ranking'} --parent ${root.id} --phase draft --brief ${'fix'} --acceptance ${'ranked'}`;
    const { run: leader } = await w.capJson<{ run: Run }>`run start ${root.id} --role leader`;
    await w.capJson`wait --any ${leader.id}:idle --timeout 30s`;
    const asked = async () =>
      (await w.capJson<{ items: Ask[] }>`ask list --task-id ${root.id}`).items.filter(
        (a) => a.kind === 'question',
      );
    expect((await asked()).map((a) => a.state)).toEqual(['open']);

    await w.capJson`plan approve ${fix.id} --expect-version ${fix.version}`;
    await until(
      async () => ((await asked())[0]?.state === 'answered' ? true : undefined),
      'the question to be answered',
    );
    expect((await asked())[0]?.answer).toMatch(/approved/i);
  });
});
