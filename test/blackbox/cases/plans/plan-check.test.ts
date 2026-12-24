// #109 acceptance: a split checked by a read-only reviewer run. Findings land on the nodes they are
// about, the tree itself is untouched, and a checker that ends without its summary is run once more.
import type { CommentThread, Run } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { checkInvariants } from '../../invariants.ts';
import { closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';

afterEach(closeAllWorlds);

interface Task {
  id: string;
  version: number;
}

async function until(what: string, fn: () => Promise<boolean>, ms = 60_000): Promise<void> {
  const end = Date.now() + ms;
  while (!(await fn())) {
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await new Promise((r) => setTimeout(r, 250));
  }
}

const notes = async (w: World, id: string): Promise<{ text: string; actor: string }[]> =>
  (
    await w.capJson<{
      items: { type: string; text?: string; actor: string }[];
    }>`task history ${id}`
  ).items
    .filter((i) => i.type === 'task.logged')
    .map((i) => ({ text: (i.text ?? '').replace(/^note: /, ''), actor: i.actor }));

const threads = async (w: World, rootId: string): Promise<CommentThread[]> =>
  (await w.capJson<{ threads: CommentThread[] }>`comment list --root-id ${rootId}`).threads;

/** A top-level task split by hand into two subtasks, the way Luke does it in the TUI. */
async function split(w: World): Promise<{ root: Task; api: Task; ui: Task }> {
  const { task: root } = await w.capJson<{ task: Task }>`task new ${'Ship login'}`;
  const { task: api } = await w.capJson<{
    task: Task;
  }>`task new API --parent ${root.id} --brief ${'Add /login'} --acceptance ${'200 on good creds'}`;
  const { task: ui } = await w.capJson<{
    task: Task;
  }>`task new UI --parent ${root.id} --brief ${'Build the form'} --acceptance ${'it works well'}`;
  return { root, api, ui };
}

describe.skipIf(!realDaemonAvailable())('plan check', { timeout: 120_000 }, () => {
  test('findings land on their nodes and go to a leader; the split is not changed', async () => {
    const w = await world({ agents: { verifier: 'plan-check', leader: 'leader-waits' } });
    const { root, api, ui } = await split(w);

    const started = await w.capJson<{ taskId: string; runId: string }>`plan check ${root.id}`;
    expect(started.taskId).toBe(root.id);
    const { run } = await w.capJson<{ run: Run }>`run get ${started.runId}`;
    // A verifier by role, but marked as a plan check so nothing shows it as acceptance (#194).
    expect(run).toMatchObject({ role: 'verifier', purpose: 'plan_check', taskId: root.id });

    await until('the check to finish', async () =>
      (await notes(w, root.id)).some((n) => n.text.startsWith('plan check done')),
    );
    const rootNotes = (await notes(w, root.id)).map((n) => n.text);
    expect(rootNotes).toContain('missing quote: refused');
    expect(rootNotes).toContainEqual(
      expect.stringMatching(/^plan check done: 2 findings\. Mostly sound; one dependency missing/),
    );
    // Findings are #161 comment threads, written by the checker run and labelled with their kind.
    const found = await threads(w, root.id);
    expect(
      found.map((t) => [t.taskId, t.label, t.field, t.quote, t.state, t.comments[0]?.author]),
    ).toEqual(
      expect.arrayContaining([
        [api.id, 'dependency', 'node', '', 'open', `run:${run.id}`],
        [ui.id, 'unverifiable', 'acceptance', 'works well', 'open', `run:${run.id}`],
      ]),
    );
    expect(found).toHaveLength(2);
    expect(found.find((t) => t.taskId === ui.id)?.anchor).not.toBeNull();
    expect(found.find((t) => t.taskId === api.id)?.comments[0]?.body).toBe(
      'needs the schema from the UI task: add a dependency',
    );

    // The person split it and asked: a leader is started for the findings (Luke 12/24).
    const forLeader = () =>
      w
        .agentLog()
        .filter((e) => e.t === 'input')
        .map((e) => String(e['text']))
        .find((t) => t.includes('Keep their split'));
    await until('a leader to get the findings', () => Promise.resolve(forLeader() !== undefined));
    expect(forLeader()).toContain('plan check done: 2 findings');
    expect(forLeader()).toContain('The findings are yours to deal with');

    // The check itself is read-only: no subtask of the split changed.
    for (const t of [api, ui]) {
      const { task } = await w.capJson<{ task: Task }>`task get ${t.id}`;
      expect(task.version).toBe(t.version);
    }
    const ended = await w.capJson<{
      outcome: string;
    }>`wait --any ${run.id}:exited,killed --timeout 30s`;
    expect(ended.outcome).toBe('met');
    expect((await checkInvariants(w)).violations).toEqual([]);
  });

  test('a checker that ends without its summary runs once more, then the check closes', async () => {
    const w = await world({ agents: { verifier: 'plan-check-silent' } });
    const { root } = await split(w);
    await w.capJson`plan check ${root.id}`;

    await until('the check to close', async () =>
      (await notes(w, root.id)).some((n) => n.text.startsWith('plan check stopped')),
    );
    const runs = await w.capJson<{ items: Run[] }>`run list --task-id ${root.id}`;
    expect(runs.items.map((r) => [r.role, r.purpose])).toEqual([
      ['verifier', 'plan_check'],
      ['verifier', 'plan_check'],
    ]);
    expect((await notes(w, root.id)).map((n) => n.text)).toContainEqual(
      expect.stringMatching(/^plan check stopped without a summary .*: 0 findings left/),
    );
    expect((await checkInvariants(w)).violations).toEqual([]);
  });

  test('refused: nothing to check, a second check of the same tree, findings from a person', async () => {
    const w = await world({ agents: { verifier: 'plan-check-silent' } });
    const { task: lone } = await w.capJson<{ task: Task }>`task new ${'Not split'}`;
    const empty = await w.cap`plan check ${lone.id} --json`;
    expect(empty.envelope).toMatchObject({ ok: false, error: { code: 'validation' } });

    const { root, api } = await split(w);
    await w.capJson`task new ${'API tests'} --parent ${api.id}`;
    await w.capJson`plan check ${root.id}`;
    // A subtree of a tree under check is part of the same plan.
    const twice = await w.cap`plan check ${api.id} --json`;
    expect(twice.envelope).toMatchObject({ ok: false, error: { code: 'conflict' } });

    const byUser = await w.cap`plan finding ${api.id} --kind unclear --body ${'hm'} --json`;
    expect(byUser.envelope).toMatchObject({ ok: false, error: { code: 'forbidden' } });
  });
});

// Rust only (the TS daemon is frozen). Benchmark 12/21: a plan approved while its check ran got
// the findings after it had started running.
describe.skipIf(!realDaemonAvailable())(
  'approving waits for a running plan check',
  { timeout: 120_000 },
  () => {
    test('approve is refused until the check reports', async () => {
      const w = await world({ agents: { verifier: 'plan-check-slow' } });
      const { root } = await split(w);
      const started = await w.capJson<{ taskId: string; runId: string }>`plan check ${root.id}`;
      const version = async () =>
        (await w.capJson<{ task: Task }>`task get ${root.id}`).task.version;
      const early =
        await w.cap`plan approve ${root.id} --expect-version ${String(await version())} --json`;
      expect(early.envelope).toMatchObject({ ok: false, error: { code: 'validation' } });
      expect(JSON.stringify(early.envelope)).toContain(`capi run stop`);
      await w.capJson`run send ${started.runId} --text ${'finish the check'}`;
      await until('the check to report', async () =>
        (await notes(w, root.id)).some((n) => n.text.startsWith('plan check done')),
      );
      await until('the check run to end', async () => {
        const runs = await w.capJson<{ items: Run[] }>`run list --task-id ${root.id}`;
        return runs.items.every((r) => r.id !== started.runId || Boolean(r.endedAt));
      });
      await w.capJson`plan approve ${root.id} --expect-version ${String(await version())}`;
    });
  },
);

describe.skipIf(!realDaemonAvailable())('plan check on submit', { timeout: 120_000 }, () => {
  test('a plan Quoll submits is checked once; the order in its prose missing from deps is found, Quoll hears it', async () => {
    const w = await world({
      agents: { captain: 'captain-plan-order', verifier: 'plan-check-order' },
      env: { CAPTAIN_PLAN_CHECK_ON_SUBMIT: '1' },
    });
    await w.capJson`captain send ${'plan login'}`;
    const root = async () =>
      (await w.capJson<{ nodes: { id: string; title: string }[] }>`task tree`).nodes.find(
        (n) => n.title === 'Login',
      );
    await until('Quoll to hear the check', async () => {
      const r = await root();
      return (
        r !== undefined &&
        (await notes(w, r.id)).some((n) => n.text === 'captain heard the plan check')
      );
    });
    const r = await root();
    const found = await threads(w, r?.id ?? '');
    expect(found.map((t) => t.label)).toEqual(['order']);
    // Captain fixed it in the tree and closed the thread with what it changed.
    expect(found[0]).toMatchObject({ state: 'resolved' });
    expect(found[0]?.comments.map((c) => c.body)).toContain('added: Login API blocks Login page');
    const tree = await w.capJson<{ deps: unknown[] }>`task tree ${r?.id ?? ''}`;
    expect(tree.deps).toHaveLength(1);
    // The checker read the prose.
    const input = w
      .agentLog()
      .filter((e) => e.t === 'input')
      .map((e) => String(e['text']))
      .find((t) => t.startsWith('# Check the plan: Login'));
    expect(input).toMatch(/First the API, then the login page/);
    // The checker's own run ending is not news for Captain: its result came as one message.
    const captainInputs = w
      .agentLog()
      .filter((e) => e.t === 'input')
      .map((e) => String(e['text']));
    expect(captainInputs.filter((t) => t.startsWith('[agent] Run '))).toEqual([]);
    // #256: fixing its own draft without asking is the default, never an order over the person's
    // own words about these findings. Only the Rust daemon has it: the TS one is frozen.
    const heard = captainInputs.find((t) => t.includes('Plan check of')) ?? '';
    expect(heard).toContain('act on the findings now');
    expect(heard).toContain(
      'If the person already told you how to handle check findings on this plan',
    );
    // The fixes changed the plan, so its note is written again: one review waits, with that note.
    expect(heard).toContain(`capi plan submit ${r?.id ?? ''} --note`);
    const asks = await w.capJson<{
      items: { kind: string; state: string; body: string }[];
    }>`ask list --task-id ${r?.id ?? ''}`;
    const open = asks.items.filter((a) => a.kind === 'plan_review' && a.state === 'open');
    expect(open.map((a) => a.body.split('\n---\n')[1])).toEqual(['two steps, the API first']);
  });

  // Rust only (the TS daemon is frozen): before, only a daemon log line said it (Mac mini 12/21).
  test('a plan kept whole says on its task that no check ran', async () => {
    const w = await world({
      agents: { captain: 'captain-plan-whole' },
      env: { CAPTAIN_PLAN_CHECK_ON_SUBMIT: '1' },
    });
    await w.capJson`captain send ${'fix the typo'}`;
    const root = async () =>
      (await w.capJson<{ nodes: { id: string; title: string }[] }>`task tree`).nodes.find(
        (n) => n.title === 'Typo',
      );
    await until('the skipped check to be noted', async () => {
      const r = await root();
      return (
        r !== undefined &&
        (await notes(w, r.id)).some((n) =>
          n.text.startsWith('plan submitted without a plan check:'),
        )
      );
    });
  });

  // Rust only (the TS daemon is frozen). Mac mini 12/21: a plan the person sent back and its
  // planner resubmitted went to them unchecked.
  test('a resubmit is checked again only after the person sent the plan back', async () => {
    const w = await world({
      agents: { captain: 'captain-plan-resubmit', verifier: 'plan-check-order' },
      env: { CAPTAIN_PLAN_CHECK_ON_SUBMIT: '1' },
    });
    await w.capJson`captain send ${'plan login'}`;
    const root = async () =>
      (await w.capJson<{ nodes: { id: string; title: string }[] }>`task tree`).nodes.find(
        (n) => n.title === 'Login',
      );
    const noted = async (text: string) => {
      const r = await root();
      return r !== undefined && (await notes(w, r.id)).some((n) => n.text === text);
    };
    const checks = () =>
      w
        .agentLog()
        .filter((e) => e.t === 'input')
        .filter((e) => String(e['text']).startsWith('# Check the plan: Login')).length;
    await until('Quoll to resubmit after the check', () => noted('resubmitted after check'));
    await new Promise((r) => setTimeout(r, 1_500));
    // Its own fixes after a check are not checked again (#194: Haiku looped eight times).
    expect(checks()).toBe(1);
    const r = await root();
    const asks = await w.capJson<{
      items: { id: string; kind: string; state: string }[];
    }>`ask list --task-id ${r?.id ?? ''}`;
    const open = asks.items.find((a) => a.kind === 'plan_review' && a.state === 'open');
    await w.capJson`ask answer ${open?.id ?? ''} --text ${'split the page into form and errors'}`;
    await until('Quoll to resubmit after the send-back', () =>
      noted('resubmitted after send-back'),
    );
    await until('a second check', () => Promise.resolve(checks() === 2));
  });

  // Real Claude, 12/24: the review filed for a planner that forgot reached the person unchecked.
  test('a plan filed for a planner that never submits it is checked too', async () => {
    const w = await world({
      agents: { captain: 'captain-plan-forgets', verifier: 'plan-check-order' },
      env: { CAPTAIN_PLAN_CHECK_ON_SUBMIT: '1' },
    });
    await w.capJson`captain send ${'plan login'}`;
    await until('Quoll to hear the check', async () => {
      const { nodes } = await w.capJson<{ nodes: { id: string }[] }>`task tree`;
      const id = nodes[0]?.id;
      return (
        id !== undefined &&
        (await notes(w, id)).some((n) => n.text === 'captain heard the plan check')
      );
    });
  });

  test('a plan the person submits is not checked on its own', async () => {
    const w = await world({
      agents: { verifier: 'plan-check-order' },
      env: { CAPTAIN_PLAN_CHECK_ON_SUBMIT: '1' },
    });
    const { root } = await split(w);
    await w.capJson`task new ${'Draft step'} --parent ${root.id} --phase draft --brief ${'x'} --acceptance ${'y'}`;
    await w.capJson`plan submit ${root.id}`;
    await new Promise((r) => setTimeout(r, 1_500));
    const runs = await w.capJson<{ items: Run[] }>`run list --task-id ${root.id}`;
    expect(runs.items).toEqual([]);
  });

  // P6 (12/22): the plan went from "being checked" to "waits for your approval" with no check done.
  test.each(['stop', 'kill9'] as const)(
    'a check cut off by a daemon %s is started again',
    async (how) => {
      const w = await world({ agents: { verifier: 'slow-task' } });
      const { root } = await split(w);
      const first = await w.capJson<{ runId: string }>`plan check ${root.id}`;
      await w.capJson`wait --any ${first.runId}:working --timeout 30s`;

      await w.daemon[how]();
      await w.daemon.start();

      const checkers = async (): Promise<Run[]> =>
        (await w.capJson<{ items: Run[] }>`run list --task-id ${root.id}`).items;
      await until('a second checker', async () => (await checkers()).length > 1);
      const next = (await checkers()).find((r) => r.id !== first.runId);
      expect(next).toMatchObject({ purpose: 'plan_check', role: 'verifier', resumedFrom: null });
      expect((await notes(w, root.id)).map((n) => n.text)).toContain(
        'plan check cut off by a daemon restart; starting it again',
      );
      await w.cap`run stop ${next?.id ?? ''} --yes --force`;
    },
  );
});
