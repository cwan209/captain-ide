// #101 acceptance: approving a plan starts its leader; workers' questions reach it, it hears about
// progress in its tree, and it cannot touch another tree (§11, §5.4, §10.4).
import { shortId, type Ask, type Run, type Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { checkInvariants } from '../../invariants.ts';
import { closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';

afterEach(closeAllWorlds);

async function until(what: string, fn: () => Promise<boolean>, ms = 60_000): Promise<void> {
  const end = Date.now() + ms;
  while (!(await fn())) {
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await new Promise((r) => setTimeout(r, 250));
  }
}

const notes = async (w: World, id: string) =>
  (await w.capJson<{ items: { text: string }[] }>`task history ${id}`).items.map((i) => i.text);

describe.skipIf(!realDaemonAvailable())('leader', { timeout: 120_000 }, () => {
  test('approve → leader starts → answers the worker → hears it reach verify', async () => {
    const w = await world({
      agents: { leader: 'leader-m3', worker: 'ask-then-finish' },
      env: { CAPTAIN_SCHEDULER: '1' },
    });
    const { task: other } = await w.capJson<{ task: Task }>`task new ${'Someone else'}`;
    const { task: root } = await w.capJson<{
      task: Task;
    }>`task new ${'Cache layer'} --phase draft --model haiku`;
    const { task: child } = await w.capJson<{
      task: Task;
    }>`task new ${'Pick a store'} --parent ${root.id} --brief ${'choose'} --acceptance ${'chosen'}`;
    await w.capJson`plan approve ${root.id} --expect-version 0`;

    await until('the leader to hear the worker reached verify', async () =>
      (await notes(w, root.id)).includes('note: heard: subtask in verify'),
    );
    const got = (await w.capJson<{ task: Task & { leaderRunId: string } }>`task get ${root.id}`)
      .task;
    expect(got.leaderRunId).toMatch(/^r_/);
    // Locked (Luke 12/16): read tools only. TS refuses in dontAsk; Rust runs every role in auto
    // mode (Luke 12/21), where the tool list and deny rules still hold.
    const start = w.agentLog().find((e) => e.t === 'start' && e['runId'] === got.leaderRunId);
    const args = (start?.['args'] ?? []) as string[];
    // Rust adds the tools that load the person's skills and MCP tools (Luke 12/21, #701).
    expect(args[args.indexOf('--tools') + 1]).toBe(
      'Bash,Read,Grep,Glob,Skill,ToolSearch,WebFetch,WebSearch',
    );
    expect(args[args.indexOf('--permission-mode') + 1]).toBe('auto');
    // Its Bash is open except the dangerous list; its read-only worktree is the sandbox's job.
    expect(args.indexOf('Bash(git push *--force*)')).toBeGreaterThan(
      args.indexOf('--disallowedTools'),
    );
    expect(await notes(w, root.id)).toContain('note: other tree: refused');
    expect((await w.capJson<{ task: Task }>`task get ${other.id}`).task.title).toBe('Someone else');

    const asks = await w.capJson<{ items: Ask[] }>`ask list --task-id ${child.id}`;
    expect(asks.items).toEqual([
      expect.objectContaining({
        routeTo: `leader:${got.leaderRunId}`,
        state: 'answered',
        answer: 'SQLite: it is a cache.',
      }),
    ]);
    expect((await w.capJson<{ task: Task }>`task get ${child.id}`).task.intent).toBe('verify');

    // Finishing the tree stops its leader.
    const child2 = (await w.capJson<{ task: Task }>`task get ${child.id}`).task;
    await w.capJson`task set ${child.id} --intent done --expect-version ${child2.version}`;
    for (const intent of ['verify', 'done']) {
      const t = (await w.capJson<{ task: Task }>`task get ${root.id}`).task;
      await w.capJson`task set ${root.id} --intent ${intent} --expect-version ${t.version}`;
    }
    const stopped = await w.capJson<{
      outcome: string;
    }>`wait --any ${got.leaderRunId}:exited,killed --timeout 30s`;
    expect(stopped.outcome).toBe('met');
    expect((await checkInvariants(w)).violations).toEqual([]);
  });

  test("a root's failed verification reaches its leader, not only the asks list (12/17)", async () => {
    const w = await world({
      agents: { leader: 'idle', worker: 'idle', verifier: 'verify-partial' },
      env: { CAPTAIN_SCHEDULER: '1' },
    });
    const { task: root } = await w.capJson<{
      task: Task;
    }>`task new ${'Report'} --phase draft --brief ${'b'} --acceptance ${'a\nb'}`;
    await w.capJson`task new ${'Part'} --parent ${root.id} --brief ${'b'} --acceptance ${'a'}`;
    await w.capJson`plan approve ${root.id} --expect-version 0`;
    let leader = '';
    await until('the leader to start', async () => {
      const t = (
        await w.capJson<{ task: Task & { leaderRunId: string | null } }>`task get ${root.id}`
      ).task;
      leader = t.leaderRunId ?? '';
      return leader !== '';
    });
    await w.capJson`wait --any ${leader}:working,idle --timeout 30s`;
    await w.capJson`task verify ${root.id}`;
    let ask: Ask | undefined;
    await until('the verify_fail ask', async () => {
      ask = (await w.capJson<{ items: Ask[] }>`ask list --task-id ${root.id}`).items.find(
        (a) => a.kind === 'verify_fail',
      );
      return ask !== undefined;
    });
    expect(ask?.routeTo).toBe(`leader:${leader}`);
    // The daemon wrote the ask itself; the leader still has to be told, or nobody acts on it.
    await until('the leader to be told', () =>
      Promise.resolve(
        w
          .agentLog()
          .some(
            (e) =>
              e.t === 'input' &&
              typeof e['text'] === 'string' &&
              e['text'].includes(`Question ${shortId(ask?.id ?? '')}`) &&
              e['text'].includes('Verification of "Report"'),
          ),
      ),
    );
  });

  test('after kill -9 the resumed leader is the leader: finishing the tree stops it', async () => {
    const w = await world({
      agents: { leader: 'idle', worker: 'idle' },
      env: { CAPTAIN_SCHEDULER: '1' },
    });
    const { task: root } = await w.capJson<{
      task: Task;
    }>`task new ${'Cache layer'} --phase draft --model haiku`;
    const { task: child } = await w.capJson<{
      task: Task;
    }>`task new ${'Pick a store'} --parent ${root.id} --brief ${'choose'} --acceptance ${'chosen'}`;
    await w.capJson`plan approve ${root.id} --expect-version 0`;
    const leaderOf = async () =>
      (await w.capJson<{ task: Task & { leaderRunId: string | null } }>`task get ${root.id}`).task
        .leaderRunId;
    await until('a leader', async () => (await leaderOf()) !== null);
    const first = (await leaderOf()) ?? '';
    await w.capJson`wait --any ${first}:working,idle --timeout 30s`;
    const { ask } = await w.capJson<{
      ask: Ask;
    }>`ask create ${'Which store?'} --task-id ${child.id} --route-to ${`leader:${first}`}`;

    await w.daemon.kill9();
    await w.daemon.start();
    let resumed = '';
    await until('the resumed leader to be recorded', async () => {
      resumed = (await leaderOf()) ?? '';
      return resumed !== first;
    });
    const run = (
      await w.capJson<{ run: { resumedFrom: string | null; role: string } }>`run get ${resumed}`
    ).run;
    expect(run).toMatchObject({ role: 'leader', resumedFrom: first });
    // What waited on the interrupted leader now waits on the resumed one.
    const moved = (await w.capJson<{ items: Ask[] }>`ask list --task-id ${child.id}`).items.find(
      (a) => a.id === ask.id,
    );
    expect(moved).toMatchObject({ state: 'open', routeTo: `leader:${resumed}` });

    for (const [id, intents] of [
      [child.id, ['verify', 'done']],
      [root.id, ['verify', 'done']],
    ] as const) {
      for (const intent of intents) {
        const t = (await w.capJson<{ task: Task }>`task get ${id}`).task;
        await w.capJson`task set ${id} --intent ${intent} --expect-version ${t.version}`;
      }
    }
    const stopped = await w.capJson<{
      outcome: string;
    }>`wait --any ${resumed}:exited,killed --timeout 30s`;
    expect(stopped.outcome).toBe('met');
    expect((await checkInvariants(w)).violations).toEqual([]);
  });

  test('a finished tree is verified on its own: PASS finishes the root and stops the leader', async () => {
    const w = await world({
      agents: { leader: 'idle', worker: 'complete-task', verifier: 'verify-pass' },
      env: { CAPTAIN_SCHEDULER: '1', CAPTAIN_AUTO_VERIFY: '1' },
    });
    const { task: root } = await w.capJson<{
      task: Task;
    }>`task new ${'Cache layer'} --phase draft --brief ${'ship'} --acceptance ${'shipped'}`;
    await w.capJson`task new ${'Pick a store'} --parent ${root.id} --brief ${'choose'} --acceptance ${'chosen'}`;
    await w.capJson`plan approve ${root.id} --expect-version 0`;

    await until(
      'the root to be done',
      async () => (await w.capJson<{ task: Task }>`task get ${root.id}`).task.intent === 'done',
    );
    const got = (await w.capJson<{ task: Task & { leaderRunId: string } }>`task get ${root.id}`)
      .task;
    const verdicts = await w.capJson<{
      items: { stage: string; result: string }[];
    }>`verdict list ${root.id}`;
    expect(verdicts.items).toEqual([
      expect.objectContaining({ stage: 'verifier', result: 'pass' }),
    ]);
    const stopped = await w.capJson<{
      outcome: string;
    }>`wait --any ${got.leaderRunId}:exited,killed --timeout 30s`;
    expect(stopped.outcome).toBe('met');
    expect((await w.capJson<{ items: Ask[] }>`ask list --state open`).items).toEqual([]);
    expect((await checkInvariants(w)).violations).toEqual([]);
  });

  test('a finished tree whose re-check fails gets a leader again, told what failed (#183)', async () => {
    const w = await world({
      agents: { leader: 'idle', worker: 'complete-task', verifier: 'verify-split' },
      env: { CAPTAIN_SCHEDULER: '1', CAPTAIN_AUTO_VERIFY: '1' },
    });
    const { task: root } = await w.capJson<{
      task: Task;
    }>`task new ${'Parse dates'} --phase draft --brief ${'parse'} --acceptance ${'parses\nhas tests'}`;
    await w.capJson`task new ${'Parser'} --parent ${root.id} --brief ${'write it'} --acceptance ${'works\nis fast'}`;
    await w.capJson`plan approve ${root.id} --expect-version 0`;
    const rootNow = async () =>
      (await w.capJson<{ task: Task & { leaderRunId: string | null } }>`task get ${root.id}`).task;
    await until('the root to be done', async () => (await rootNow()).intent === 'done');
    const first = (await rootNow()).leaderRunId ?? '';
    await w.capJson`wait --any ${first}:exited,killed --timeout 30s`;

    // The person checks it again (TUI `t`) with a stricter verifier: no longer holds.
    await w.capJson`task verify ${root.id} --model ${'sonnet'}`;
    await until('a second leader', async () => {
      const t = await rootNow();
      return t.intent === 'todo' && t.leaderRunId !== null && t.leaderRunId !== first;
    });
    const second = (await rootNow()).leaderRunId ?? '';
    await until('the new leader to be told what failed', () =>
      Promise.resolve(
        w
          .agentLog()
          .some(
            (e) =>
              e.t === 'input' &&
              typeof e['text'] === 'string' &&
              e['text'].includes('checked again, and it no longer holds') &&
              e['text'].includes('no test for empty input'),
          ),
      ),
    );
    // Nothing changed yet, so nothing is checked again on its own: one verifier run per check.
    await new Promise((r) => setTimeout(r, 2000));
    const verdicts = await w.capJson<{ items: { result: string }[] }>`verdict list ${root.id}`;
    expect(verdicts.items.map((v) => v.result).sort()).toEqual(['partial', 'pass']);
    // The person's answer reaches that leader.
    const ask = (await w.capJson<{ items: Ask[] }>`ask list --task-id ${root.id} --state open`)
      .items[0];
    expect(ask?.kind).toBe('verify_fail');
    await w.capJson`ask answer ${ask?.id ?? ''} --text ${'add a test for empty input'}`;
    await until('the leader to hear the answer', () =>
      Promise.resolve(
        w
          .agentLog()
          .some(
            (e) =>
              e.t === 'input' &&
              typeof e['text'] === 'string' &&
              e['text'].includes('add a test for empty input'),
          ),
      ),
    );
    expect((await rootNow()).leaderRunId).toBe(second);
    expect((await checkInvariants(w)).violations).toEqual([]);
  });

  test('a leader started by hand is the leader: no second one, and it stops with the tree (#183)', async () => {
    const w = await world({
      agents: { leader: 'idle', worker: 'complete-task', verifier: 'verify-pass' },
      env: {
        CAPTAIN_SCHEDULER: '1',
        CAPTAIN_AUTO_VERIFY: '1',
        CAPTAIN_SCHEDULER_SETTLE_MS: '2000',
      },
    });
    const { task: root } = await w.capJson<{
      task: Task;
    }>`task new ${'Cache layer'} --phase draft --brief ${'ship'} --acceptance ${'shipped'}`;
    await w.capJson`task new ${'Pick a store'} --parent ${root.id} --brief ${'choose'} --acceptance ${'chosen'}`;
    await w.capJson`plan approve ${root.id} --expect-version 0`;
    // No --role: a worker here would do the whole tree's work itself.
    const { run: mine } = await w.capJson<{ run: Run }>`run start ${root.id}`;
    expect(mine.role).toBe('leader');

    await until(
      'the root to be done',
      async () => (await w.capJson<{ task: Task }>`task get ${root.id}`).task.intent === 'done',
    );
    const leaders = (await w.capJson<{ items: Run[] }>`run list --task-id ${root.id}`).items.filter(
      (r) => r.role === 'leader',
    );
    expect(leaders.map((r) => r.id)).toEqual([mine.id]);
    const stopped = await w.capJson<{
      outcome: string;
    }>`wait --any ${mine.id}:exited,killed --timeout 30s`;
    expect(stopped.outcome).toBe('met');
    expect((await checkInvariants(w)).violations).toEqual([]);
  });

  test("a finished tree closes its agents' questions, not the person's (#177)", async () => {
    const w = await world({ agents: { leader: 'leader-asks-approval', worker: 'ask-leader' } });
    const { task: root } = await w.capJson<{ task: Task }>`task new ${'Cache layer'}`;
    const { task: kid } = await w.capJson<{
      task: Task;
    }>`task new ${'Pick a store'} --parent ${root.id} --brief ${'choose'} --acceptance ${'chosen'}`;
    const { run: leader } = await w.capJson<{ run: Run }>`run start ${root.id} --role leader`;
    await w.capJson`wait --any ${leader.id}:idle --timeout 30s`;
    await w.capJson`run start ${kid.id}`;
    const asks = async () => (await w.capJson<{ items: Ask[] }>`ask list --limit 200`).items;
    await until("the worker's question", async () =>
      (await asks()).some((a) => a.taskId === kid.id && a.author.startsWith('run:')),
    );
    const { ask: mine } = await w.capJson<{
      ask: Ask;
    }>`ask create ${'Keep the old cache?'} --task-id ${kid.id}`;

    const v = (await w.capJson<{ task: Task }>`task get ${root.id}`).task.version;
    await w.capJson`task set ${root.id} --intent done --expect-version ${v} --yes`;
    await until("the agents' questions to close", async () =>
      (await asks()).filter((a) => a.author.startsWith('run:')).every((a) => a.state !== 'open'),
    );
    const all = await asks();
    expect(
      all
        .filter((a) => a.author.startsWith('run:'))
        .map((a) => a.taskId)
        .sort(),
    ).toEqual([root.id, kid.id].sort());
    expect(all.find((a) => a.id === mine.id)?.state).toBe('open');
  });
});
