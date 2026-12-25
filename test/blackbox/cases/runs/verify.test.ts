// #102 acceptance: an agent handing its task to verification runs the workspace's verify commands,
// then a verifier agent that records a verdict. PASS finishes the task and frees the worker; a
// failed check or a partial verdict goes back to the worker and to the Needs-you list (§13).
import { writeFileSync } from 'node:fs';
import { join } from 'node:path';
import type { Ask, ResultOf, Run, Task } from '@captain/protocol';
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

interface VerdictRow {
  stage: string;
  result: string;
  passed: number | null;
  total: number | null;
  summary: string;
  verifierRunId: string | null;
}

const verdicts = async (w: World, id: string) =>
  (await w.capJson<{ items: VerdictRow[] }>`verdict list ${id}`).items;
const asksOf = async (w: World, id: string) =>
  (await w.capJson<{ items: Ask[] }>`ask list --task-id ${id}`).items;
const getTask = async (w: World, id: string) =>
  (await w.capJson<{ task: Task }>`task get ${id}`).task;

function verifyCommands(w: World, commands: string[]): void {
  writeFileSync(join(w.home, 'config.json'), JSON.stringify({ verify: { commands } }));
}

async function startWorker(w: World, title: string): Promise<{ task: Task; run: Run }> {
  const { task } = await w.capJson<{
    task: Task;
  }>`task new ${title} --brief ${'do it'} --acceptance ${'it works\nREADME says so'}`;
  const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
  return { task, run };
}

describe.skipIf(!realDaemonAvailable())('verify', { timeout: 120_000 }, () => {
  test('commands pass → verifier PASS → task done, worker and verifier stopped', async () => {
    const w = await world({
      agents: { worker: 'complete-task', verifier: 'verify-pass' },
      env: { CAPTAIN_AUTO_VERIFY: '1' },
    });
    verifyCommands(w, ['echo linted']);
    const { task, run } = await startWorker(w, 'Add login page');

    await until('the task to be done', async () => (await getTask(w, task.id)).intent === 'done');
    const got = await verdicts(w, task.id);
    expect(got.map((v) => [v.stage, v.result])).toEqual(
      expect.arrayContaining([
        ['commands', 'pass'],
        ['verifier', 'pass'],
      ]),
    );
    const judged = got.find((v) => v.stage === 'verifier');
    expect(judged).toMatchObject({ passed: 1, total: 1, summary: 'all criteria hold' });
    expect(judged?.verifierRunId).toMatch(/^r_/);
    const { commands } = await w.capJson<
      ResultOf<'verdict.checks'>
    >`verdict checks ${task.id} --run-id ${judged?.verifierRunId ?? ''}`;
    expect(commands).toMatchObject([{ command: 'echo linted', state: 'passed', output: 'linted' }]);

    // Stopped because their work is done: a normal end, not a kill (#103 follow-up).
    for (const id of [run.id, judged?.verifierRunId ?? '']) {
      const stopped = await w.capJson<{
        outcome: string;
      }>`wait --any ${id}:exited,killed --timeout 30s`;
      expect(stopped.outcome).toBe('met');
      expect((await w.capJson<{ run: Run }>`run get ${id}`).run.state).toBe('exited');
    }
    expect(await asksOf(w, task.id)).toEqual([]);
    expect((await checkInvariants(w)).violations).toEqual([]);
  });

  test('a failing verify command → fail verdict, Needs you, task back to todo, no verifier', async () => {
    const w = await world({
      agents: { worker: 'complete-task', verifier: 'verify-pass' },
      env: { CAPTAIN_AUTO_VERIFY: '1' },
    });
    verifyCommands(w, ['echo formatted', 'echo lint broke >&2; exit 3', 'echo never']);
    const { task, run } = await startWorker(w, 'Fix the build');

    await until('a verify_fail ask', async () =>
      (await asksOf(w, task.id)).some((a) => a.kind === 'verify_fail'),
    );
    const [ask] = await asksOf(w, task.id);
    expect(ask).toMatchObject({ kind: 'verify_fail', routeTo: 'user', state: 'open' });
    expect(ask?.body).toMatch(/lint broke/);
    expect(ask?.body).toMatch(/exit code 3/);
    const got = await verdicts(w, task.id);
    expect(got).toEqual([
      expect.objectContaining({ stage: 'commands', result: 'fail', verifierRunId: null }),
    ]);
    // All commands of the round stay with its worker's run; the app finds them by the failure's text.
    const { commands } = await w.capJson<
      ResultOf<'verdict.checks'>
    >`verdict checks ${task.id} --run-id ${run.id}`;
    expect(commands.map((c) => c.state)).toEqual(['passed', 'failed', 'waiting']);
    expect(got[0]).toMatchObject({
      runId: run.id,
      summary: `\`${commands[1]?.command ?? ''}\` failed:\n${commands[1]?.output ?? ''}`,
    });
    expect((await getTask(w, task.id)).intent).toBe('todo');
    const runs = await w.capJson<{ items: Run[] }>`run list --task-id ${task.id}`;
    expect(runs.items.map((r) => r.role)).toEqual(['worker']);
    await w.cap`run stop ${run.id} --yes`;

    // Fixed by hand; the person verifies again (TUI t) and a pass finishes the task from todo.
    verifyCommands(w, ['true']);
    await w.capJson`task verify ${task.id}`;
    await until('the task to be done', async () => (await getTask(w, task.id)).intent === 'done');
    expect((await checkInvariants(w)).violations).toEqual([]);
  });

  // Real Claude 12/23: a red card for the seconds until the worker had mended it, three in a day.
  test('no card while its worker mends it, and one when that worker stops instead', async () => {
    const w = await world({
      agents: { worker: 'complete-task', verifier: 'verify-partial' },
      env: { CAPTAIN_AUTO_VERIFY: '1', CAPTAIN_WORKER_HANDOVER: '1' },
    });
    const { task, run } = await startWorker(w, 'Document the API');
    const told = (what: string) => w.agentLog().some((e) => String(e['text']).includes(what));

    await until('the worker to hear of it', () => Promise.resolve(told('Fix this, then set')));
    expect(await asksOf(w, task.id)).toEqual([]);
    expect((await getTask(w, task.id)).intent).toBe('todo');

    await until('the card', async () => (await asksOf(w, task.id)).length > 0);
    expect(told('is still todo')).toBe(true);
    const asks = await asksOf(w, task.id);
    expect(asks).toEqual([
      expect.objectContaining({ kind: 'verify_fail', routeTo: 'user', state: 'open' }),
    ]);
    expect(asks[0]?.runId).toBe(run.id);
    expect(asks[0]?.body).toMatch(/partial \(1\/2\):\n[^]*README not updated/);
    expect(asks[0]?.body).toContain('stopped without handing it over again');

    // Told once: not again when it ends one more turn.
    await w.capJson`run send ${run.id} --text ${'anything new?'}`;
    await new Promise((r) => setTimeout(r, 1500));
    expect(await asksOf(w, task.id)).toHaveLength(1);
  });

  // Only its first stop was: the person had answered, and waited for good.
  test('a worker that stops again after the answer to that card is heard', async () => {
    const w = await world({
      agents: { worker: 'complete-task', verifier: 'verify-partial' },
      env: { CAPTAIN_AUTO_VERIFY: '1', CAPTAIN_WORKER_HANDOVER: '1' },
    });
    const { task } = await startWorker(w, 'Document the API');
    await until('the card', async () => (await asksOf(w, task.id)).length > 0);
    const [card] = await asksOf(w, task.id);
    await w.capJson`ask answer ${card?.id ?? ''} --text ${'leave the README as it is'}`;
    await until('its reply', async () =>
      (await asksOf(w, task.id)).some((a) => a.kind === 'stuck' && a.state === 'open'),
    );
  });

  test('a partial verdict carries its score to Needs you and keeps the worker', async () => {
    const w = await world({
      agents: { worker: 'complete-task', verifier: 'verify-partial' },
      env: { CAPTAIN_AUTO_VERIFY: '1' },
    });
    const { task, run } = await startWorker(w, 'Document the API');

    await until('a verify_fail ask', async () =>
      (await asksOf(w, task.id)).some((a) => a.kind === 'verify_fail'),
    );
    const [ask] = await asksOf(w, task.id);
    expect(ask?.body).toMatch(/partial \(1\/2\)/);
    expect(ask?.body).toMatch(/README not updated/);
    expect(await verdicts(w, task.id)).toEqual([
      expect.objectContaining({ stage: 'verifier', result: 'partial', passed: 1, total: 2 }),
    ]);
    expect((await getTask(w, task.id)).intent).toBe('todo');
    const worker = (await w.capJson<{ run: Run }>`run get ${run.id}`).run;
    expect(['idle', 'working']).toContain(worker.state);

    // The person takes it as it is (#578): a pass that keeps what the check found, and done.
    expect(ask?.options).toEqual(['Accept as is']);
    await w.capJson`ask answer ${ask?.id ?? ''} --text ${'Accept as is'}`;
    await until('the task to be done', async () => (await getTask(w, task.id)).intent === 'done');
    const accepted = (await verdicts(w, task.id))[0];
    expect(accepted).toMatchObject({ result: 'pass', passed: 1, total: 2, verifierRunId: null });
    expect(accepted?.summary).toMatch(/Accepted as is by the person[^]*README not updated/);
    expect((await checkInvariants(w)).violations).toEqual([]);
  });

  test('a person runs task verify; a verifier that records nothing raises stuck', async () => {
    const w = await world({ agents: { verifier: 'verify-silent' } });
    const { task } = await w.capJson<{ task: Task }>`task new ${'Check by hand'}`;
    const started = await w.capJson<{
      verdict: unknown;
      verifierRunId: string | null;
    }>`task verify ${task.id}`;
    expect(started.verdict).toBeNull();
    expect(started.verifierRunId).toMatch(/^r_/);

    await until('a stuck ask', async () =>
      (await asksOf(w, task.id)).some((a) => a.kind === 'stuck'),
    );
    expect(await verdicts(w, task.id)).toEqual([]);
    // A quiet panel is started again once before the person is asked.
    const verifiers = (await w.capJson<{ items: Run[] }>`run list`).items.filter(
      (r) => r.role === 'verifier' && r.taskId === task.id,
    );
    // The first, the same one asked for its verdict, and a new one.
    expect(verifiers).toHaveLength(3);
    expect((await checkInvariants(w)).violations).toEqual([]);
  });

  test('a verifier that changes the worktree has its verdict thrown away', async () => {
    const w = await world({ agents: { verifier: 'verify-edits' } });
    const { task } = await w.capJson<{
      task: Task;
    }>`task new ${'Fix typo'} --brief ${'fix'} --acceptance ${'no typo'}`;
    await w.capJson`task set ${task.id} --intent verify --expect-version ${task.version}`;
    await w.capJson`task verify ${task.id}`;

    await until('a stuck ask', async () =>
      (await asksOf(w, task.id)).some((a) => a.kind === 'stuck'),
    );
    const [ask] = (await asksOf(w, task.id)).filter((a) => a.kind === 'stuck');
    expect(ask?.body).toMatch(/verdict is void/);
    expect((await getTask(w, task.id)).intent).toBe('verify');
    expect((await checkInvariants(w)).violations).toEqual([]);
  });

  test('a verifier appending to a file the worker left modified still voids its verdict (#177)', async () => {
    const w = await world({ agents: { worker: 'dirty-readme', verifier: 'verify-appends-dirty' } });
    const { task } = await w.capJson<{
      task: Task;
    }>`task new ${'Fix typo'} --brief ${'fix'} --acceptance ${'no typo'}`;
    const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
    await w.capJson`wait --any ${run.id}:idle --timeout 60s`;
    const t = await getTask(w, task.id);
    await w.capJson`task set ${task.id} --intent verify --expect-version ${t.version}`;
    await w.capJson`task verify ${task.id}`;

    await until('a stuck ask', async () =>
      (await asksOf(w, task.id)).some((a) => a.kind === 'stuck'),
    );
    const [ask] = (await asksOf(w, task.id)).filter((a) => a.kind === 'stuck');
    expect(ask?.body).toMatch(/verdict is void/);
    expect((await getTask(w, task.id)).intent).toBe('verify');
  });

  // The TS daemon misses this one: a link to a directory makes `git hash-object` fail for the whole
  // batch, so every dirty file is compared by status alone. Fixed in the Rust daemon only (TS frozen).
  test('the same append is caught beside a link to a directory (#177, Rust)', async () => {
    const w = await world({ agents: { worker: 'code-wip', verifier: 'verify-appends-dirty' } });
    const { task } = await w.capJson<{
      task: Task;
    }>`task new ${'Fix typo'} --brief ${'fix'} --acceptance ${'no typo'}`;
    const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
    await w.capJson`wait --any ${run.id}:idle --timeout 60s`;
    const t = await getTask(w, task.id);
    await w.capJson`task set ${task.id} --intent verify --expect-version ${t.version}`;
    await w.capJson`task verify ${task.id}`;
    await until('a stuck ask', async () =>
      (await asksOf(w, task.id)).some((a) => a.kind === 'stuck'),
    );
    expect((await getTask(w, task.id)).intent).toBe('verify');
  });

  test('after three failed checks the next one goes to the person, not the leader', async () => {
    const w = await world({ agents: { leader: 'idle', verifier: 'verify-partial' } });
    const { task: root } = await w.capJson<{ task: Task }>`task new ${'Ship search'}`;
    const { task } = await w.capJson<{
      task: Task;
    }>`task new ${'Rank results'} --parent ${root.id} --brief ${'rank'} --acceptance ${'ranked\nfast'}`;
    const { run: leader } = await w.capJson<{ run: Run }>`run start ${root.id} --role leader`;
    await w.capJson`wait --any ${leader.id}:working,idle --timeout 30s`;
    const routes: string[] = [];
    for (let round = 1; round <= 3; round++) {
      await w.capJson`task verify ${task.id}`;
      await until(`failed check ${String(round)}`, async () =>
        (await asksOf(w, task.id)).some((a) => a.kind === 'verify_fail' && a.state === 'open'),
      );
      const open = (await asksOf(w, task.id)).find(
        (a) => a.kind === 'verify_fail' && a.state === 'open',
      );
      routes.push(open?.routeTo ?? '');
      await w.capJson`ask dismiss ${open?.id ?? ''}`;
    }
    expect(routes).toEqual([`leader:${leader.id}`, `leader:${leader.id}`, 'user']);
  });

  test("a leader's answer to a failed check of an idle task checks it again", async () => {
    const w = await world({
      agents: { leader: 'leader-answers', verifier: 'verify-partial' },
      env: { CAPTAIN_AUTO_VERIFY: '1' },
    });
    const { task: root } = await w.capJson<{ task: Task }>`task new ${'Ship search'}`;
    const { task } = await w.capJson<{
      task: Task;
    }>`task new ${'Rank results'} --parent ${root.id} --brief ${'rank'} --acceptance ${'ranked\nfast'}`;
    await w.capJson`run start ${root.id} --role leader`;
    await w.capJson`task verify ${task.id}`;
    // The leader answers the first failure; nobody works on the task, so it is checked again.
    await until('a second failed check', async () => {
      const fails = (await asksOf(w, task.id)).filter((a) => a.kind === 'verify_fail');
      return fails.length === 2 && fails.some((a) => a.state === 'answered');
    });
    const verifiers = (await w.capJson<{ items: Run[] }>`run list`).items.filter(
      (r) => r.role === 'verifier' && r.taskId === task.id,
    );
    expect(verifiers).toHaveLength(2);
    expect((await checkInvariants(w)).violations).toEqual([]);
  });

  test("the person's answer to a failed check reaches the leader, then the task is checked again", async () => {
    const w = await world({
      agents: { leader: 'idle', verifier: 'verify-partial' },
      env: { CAPTAIN_AUTO_VERIFY: '1' },
    });
    const { task: root } = await w.capJson<{ task: Task }>`task new ${'Ship search'}`;
    const { task } = await w.capJson<{
      task: Task;
    }>`task new ${'Rank results'} --parent ${root.id} --brief ${'rank'} --acceptance ${'ranked\nfast'}`;
    const { run: leader } = await w.capJson<{ run: Run }>`run start ${root.id} --role leader`;
    await w.capJson`wait --any ${leader.id}:working,idle --timeout 30s`;
    await w.capJson`task verify ${task.id}`;
    await until('a failed check', async () =>
      (await asksOf(w, task.id)).some((a) => a.kind === 'verify_fail' && a.state === 'open'),
    );
    const first = (await asksOf(w, task.id)).find((a) => a.kind === 'verify_fail');
    await w.capJson`ask route ${first?.id ?? ''} --route-to user`;
    await w.capJson`ask answer ${first?.id ?? ''} --text ${'README 不用改，再验一次'}`;

    await until('a second check', async () => {
      const verifiers = (await w.capJson<{ items: Run[] }>`run list`).items.filter(
        (r) => r.role === 'verifier' && r.taskId === task.id,
      );
      return verifiers.length === 2;
    });
    const log = w.agentLog();
    const pids = new Set(
      log.filter((e) => e.t === 'start' && e['runId'] === leader.id).map((e) => e.pid),
    );
    const heard = log
      .filter((e) => e.t === 'input' && pids.has(e.pid))
      .map((e) => String(e['text']));
    expect(heard.some((t) => t.includes('README 不用改') && t.includes('Rank results'))).toBe(true);
  });

  test('it is checked again too when Quoll restarts in the middle of that leader’s turn', async () => {
    const w = await world({
      agents: { leader: 'slow-on-failed-check', verifier: 'verify-partial' },
      env: { CAPTAIN_AUTO_VERIFY: '1' },
    });
    const { task: root } = await w.capJson<{ task: Task }>`task new ${'Ship search'}`;
    const { task } = await w.capJson<{
      task: Task;
    }>`task new ${'Rank results'} --parent ${root.id} --brief ${'rank'} --acceptance ${'ranked\nfast'}`;
    const { run: leader } = await w.capJson<{ run: Run }>`run start ${root.id} --role leader`;
    await w.capJson`wait --any ${leader.id}:idle --timeout 30s`;
    await w.capJson`task verify ${task.id}`;
    const failed = async () =>
      (await asksOf(w, task.id)).find((a) => a.kind === 'verify_fail' && a.state === 'open');
    await until('a failed check', async () => (await failed()) !== undefined);
    const ask = await failed();
    await w.capJson`ask route ${ask?.id ?? ''} --route-to user`;
    await w.capJson`ask answer ${ask?.id ?? ''} --text ${'Check it once more'}`;
    await until('the leader to hear', () =>
      Promise.resolve(
        w.agentLog().some((e) => e.t === 'input' && String(e['text']).includes('once more')),
      ),
    );
    await w.daemon.stop();
    await w.daemon.start();
    await until(
      'a second check',
      async () =>
        (await w.capJson<{ items: Run[] }>`run list`).items.filter(
          (r) => r.role === 'verifier' && r.taskId === task.id,
        ).length === 2,
    );
  });

  // Mac mini 12/25: auto mode refused the verdict, and a second verifier walked the site again.
  test('a verifier that leaves without a verdict is asked for it in its own session', async () => {
    const w = await world({ agents: { verifier: 'verify-silent-first' } });
    const { task } = await w.capJson<{
      task: Task;
    }>`task new ${'Fix typo'} --brief ${'fix'} --acceptance ${'no typo'}`;
    await w.capJson`task set ${task.id} --intent verify --expect-version ${task.version}`;
    await w.capJson`task verify ${task.id}`;
    await until('the task to be done', async () => (await getTask(w, task.id)).intent === 'done');
    const verifiers = (await w.capJson<{ items: Run[] }>`run list`).items
      .filter((r) => r.role === 'verifier' && r.taskId === task.id)
      .sort((a, b) => a.id.localeCompare(b.id));
    expect(verifiers).toHaveLength(2);
    expect(verifiers[1]).toMatchObject({
      resumedFrom: verifiers[0]?.id,
      sessionRef: verifiers[0]?.sessionRef,
    });
    expect(await asksOf(w, task.id)).toEqual([]);
    expect((await checkInvariants(w)).violations).toEqual([]);
  });

  test('a change a verifier leaves behind is undone and the task checked again', async () => {
    const w = await world({ agents: { verifier: 'verify-edits-once' } });
    const { task } = await w.capJson<{
      task: Task;
    }>`task new ${'Fix typo'} --brief ${'fix'} --acceptance ${'no typo'}`;
    await w.capJson`task set ${task.id} --intent verify --expect-version ${task.version}`;
    await w.capJson`task verify ${task.id}`;
    await until('the task to be done', async () => (await getTask(w, task.id)).intent === 'done');
    expect((await asksOf(w, task.id)).filter((a) => a.kind === 'stuck')).toEqual([]);
    const verifiers = (await w.capJson<{ items: Run[] }>`run list`).items.filter(
      (r) => r.role === 'verifier' && r.taskId === task.id,
    );
    expect(verifiers).toHaveLength(2);
    expect((await checkInvariants(w)).violations).toEqual([]);
  });

  test('a done task checked again by a person that comes back partial reopens (#183)', async () => {
    const w = await world({ agents: { verifier: 'verify-split' } });
    const { task } = await w.capJson<{
      task: Task;
    }>`task new ${'Parse dates'} --brief ${'parse'} --acceptance ${'parses\nhas tests'}`;
    await w.capJson`task verify ${task.id} --model ${'haiku'}`;
    await until('the task to be done', async () => (await getTask(w, task.id)).intent === 'done');

    // TUI `t` on the finished task: this time the check finds a gap.
    await w.capJson`task verify ${task.id} --model ${'sonnet'}`;
    await until('the task to reopen', async () => (await getTask(w, task.id)).intent === 'todo');
    const asks = await asksOf(w, task.id);
    expect(asks).toEqual([
      expect.objectContaining({ kind: 'verify_fail', state: 'open', routeTo: 'user' }),
    ]);
    expect(asks[0]?.body).toMatch(/partial \(1\/2\):\s+no test for empty input/);
    expect((await checkInvariants(w)).violations).toEqual([]);
  });

  test('cross-verify (#40): verifiers that disagree reach Needs you, the task stays in verify', async () => {
    const w = await world({ agents: { verifier: 'verify-split' } });
    const { task } = await w.capJson<{
      task: Task;
    }>`task new ${'Parse dates'} --brief ${'parse'} --acceptance ${'parses\nhas tests'}`;
    await w.capJson`task set ${task.id} --intent verify --expect-version ${task.version}`;
    const started = await w.capJson<{
      verifierRunIds: string[];
    }>`task verify ${task.id} --verifiers ${'haiku,sonnet'}`;
    expect(started.verifierRunIds).toHaveLength(2);

    await until('a verify_fail ask', async () =>
      (await asksOf(w, task.id)).some((a) => a.kind === 'verify_fail'),
    );
    const [ask] = await asksOf(w, task.id);
    expect(ask?.body).toMatch(/Verifiers disagree/);
    expect(ask?.body).toMatch(/haiku: pass 2\/2/);
    expect(ask?.body).toMatch(/sonnet: partial 1\/2: no test for empty input/);
    expect((await verdicts(w, task.id)).map((v) => v.result).sort()).toEqual(['partial', 'pass']);
    expect((await getTask(w, task.id)).intent).toBe('verify');
    for (const id of started.verifierRunIds) {
      const stopped = await w.capJson<{
        outcome: string;
      }>`wait --any ${id}:exited,killed --timeout 30s`;
      expect(stopped.outcome).toBe('met');
    }
    expect((await checkInvariants(w)).violations).toEqual([]);
  });
});
