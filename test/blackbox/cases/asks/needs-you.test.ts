// #25 acceptance: an agent's permission request lands in Needs you, the user decides it there, and
// the agent carries on; a worker's question goes to its leader and the answer comes back.
// Runs with CAPTAIN_BLACKBOX_REAL=1 (set in CI).
import { readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import {
  ANSWER_IN_TERMINAL,
  decidableInCaptain,
  type Ask,
  type Run,
  type Task,
} from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { checkInvariants } from '../../invariants.ts';
import { closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';
import { pressKeys } from '../../keys.ts';

afterEach(closeAllWorlds);

async function openAsk(w: World, args: string, timeoutMs = 30_000): Promise<Ask> {
  const until = Date.now() + timeoutMs;
  for (;;) {
    const r = await w.capArgv(['ask', 'list', '--state', 'open', ...args.split(' '), '--json']);
    const items = (JSON.parse(r.stdout) as { data: { items: Ask[] } }).data.items;
    const [first] = items;
    if (first !== undefined) return first;
    if (Date.now() > until) throw new Error(`no open ask (${args})\n${w.daemon.output()}`);
    await new Promise((res) => setTimeout(res, 200));
  }
}

// Each case waits on several real processes; the per-step budgets below say which step was slow,
// and the case budget has to be larger than their sum or a slow run fails with no clue.
describe.skipIf(!realDaemonAvailable())('asks: Needs you', { timeout: 90_000 }, () => {
  // Archiving closes a task's cards; one made after it waited where nobody looks (12/23).
  test('an archived task takes no new question', async () => {
    const w = await world({});
    const { task } = await w.capJson<{ task: Task }>`task new ${'Put away'}`;
    await w.capJson`task archive ${task.id} --yes`;
    const r = await w.capArgv(['ask', 'create', 'Which one?', '--task-id', task.id, '--json']);
    expect(r.stdout + r.stderr).toContain('is archived');
    const open = await w.capJson<{ items: Ask[] }>`ask list --state open`;
    expect(open.items).toEqual([]);
  });

  test('permission: allow and deny in Quoll reach the waiting agent', async () => {
    const w = await world({ agents: { worker: 'ask-permission' } });
    const { task } = await w.capJson<{ task: Task }>`task new ${'Clean the build'}`;
    const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;

    const first = await openAsk(w, '--route-to user');
    expect(first).toMatchObject({ kind: 'permission', runId: run.id, taskId: task.id });
    expect(first.body).toContain('touch approved.txt');
    // The home badge counts it while it is open.
    const tree = await w.capJson<{
      nodes: { id: string; badges: { asksForUser: number } }[];
    }>`task tree`;
    expect(tree.nodes.find((n) => n.id === task.id)?.badges.asksForUser).toBe(1);

    await w.capJson`ask decide ${first.id} --decision allow`;
    const second = await openAsk(w, '--route-to user');
    expect(second.id).not.toBe(first.id);
    expect(second.body).toContain('Write');
    await w.capJson`ask decide ${second.id} --decision deny --message ${'not outside the repo'}`;

    const waited = await w.capJson<{ outcome: string }>`wait --any ${run.id}:idle --timeout 60s`;
    expect(waited.outcome).toBe('met');
    const decisions = w
      .agentLog()
      .filter((e) => e.t === 'permission')
      .map((e) => ({ tool: e['tool'], answer: e['answer'], approved: e['approved'] }));
    expect(decisions).toEqual([
      { tool: 'Bash', answer: 'hook', approved: true },
      { tool: 'Write', answer: 'hook', approved: false },
    ]);
    const answered = await w.capJson<{ items: Ask[] }>`ask list --task-id ${task.id}`;
    expect(answered.items.map((a) => [a.state, a.answer])).toEqual([
      ['answered', 'deny: not outside the repo'],
      ['answered', 'allow'],
    ]);

    await w.cap`run stop ${run.id} --yes`;
    expect((await checkInvariants(w)).violations).toEqual([]);
  });

  test('a dismissed permission is a no: the agent goes on', async () => {
    const w = await world({ agents: { worker: 'ask-permission' } });
    const { task } = await w.capJson<{ task: Task }>`task new ${'Clean the build'}`;
    const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
    const first = await openAsk(w, '--route-to user');
    await w.capJson`ask dismiss ${first.id}`;
    const second = await openAsk(w, '--route-to user');
    expect(second.id).not.toBe(first.id);
    await w.capJson`ask dismiss ${second.id} --reason ${'not now'}`;
    const waited = await w.capJson<{ outcome: string }>`wait --any ${run.id}:idle --timeout 60s`;
    expect(waited.outcome).toBe('met');
    const decisions = w.agentLog().filter((e) => e.t === 'permission');
    expect(decisions.map((e) => e['approved'])).toEqual([false, false]);
    await w.cap`run stop ${run.id} --yes`;
    expect((await checkInvariants(w)).violations).toEqual([]);
  });

  test('permission cards show what is being approved, and a sandbox escape is marked (#131)', async () => {
    const w = await world({ agents: { worker: 'ask-permission-content' } });
    const { task } = await w.capJson<{ task: Task }>`task new ${'Install the tool'}`;
    const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;

    const bash = await openAsk(w, '--route-to user');
    const [summary, ...rest] = bash.body.split('\n');
    // What the agent says it is for, then the whole command, both lines, once (Luke 12/22). The
    // frozen TS adapter still leads with the command.
    expect(summary).toMatch(/^⚠ OUTSIDE SANDBOX · Install the tool$/);
    expect(rest.join('\n')).toContain('| sh -s -- --prefix /usr/local');
    expect(bash.body.match(/curl -fsS/g)).toHaveLength(1);
    await w.capJson`ask decide ${bash.id} --decision deny`;

    const write = await openAsk(w, '--route-to user');
    expect(write.id).not.toBe(bash.id);
    expect(write.body.split('\n')[0]).toBe('Write: config/prod.env');
    expect(write.body).toContain('API_URL=https://api.example.com\nDEBUG=false');
    expect(write.body).not.toContain('OUTSIDE SANDBOX');
    await w.capJson`ask decide ${write.id} --decision deny`;

    await w.capJson`wait --any ${run.id}:idle --timeout 60s`;
    await w.cap`run stop ${run.id} --yes`;
    expect((await checkInvariants(w)).violations).toEqual([]);
  });

  // Luke 12/22: a PR review stopped for a card before every `gh pr view`; then "all the read access
  // should be allowed": commands outside the sandbox, files, MCP queries.
  test('reads need no card; a lookup with a write chained on does', async () => {
    const w = await world({ agents: { worker: 'ask-gh' } });
    const { task } = await w.capJson<{ task: Task }>`task new ${'Review the PR'}`;
    const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
    const ask = await openAsk(w, '--route-to user');
    expect(ask.body).toContain('gh pr comment 12');
    await w.capJson`ask decide ${ask.id} --decision deny`;
    await w.capJson`wait --any ${run.id}:idle --timeout 60s`;
    const { items } = await w.capJson<{ items: Ask[] }>`ask list --task-id ${task.id}`;
    expect(items).toHaveLength(1);
    expect(
      w
        .agentLog()
        .filter((e) => e.t === 'permission')
        .map((e) => e['approved']),
    ).toEqual([true, true, true, true, false]);
    await w.cap`run stop ${run.id} --yes`;
    expect((await checkInvariants(w)).violations).toEqual([]);
  });

  // Without a sandbox the second kind is the only one, and it could not be allowed for the task (12/24).
  test.each(['ask-same-command', 'ask-stopped-command'])(
    'allowing a command for the task covers that exact command and nothing else (%s)',
    async (worker) => {
      const w = await world({ agents: { worker } });
      const { task } = await w.capJson<{ task: Task }>`task new ${'Clear the cache'}`;
      const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
      const first = await openAsk(w, '--route-to user');
      expect(first.body).toContain('uv cache clean');
      await w.capJson`ask decide ${first.id} --decision allow --scope task`;
      // The same command again runs without a card; one more word asks again.
      const second = await openAsk(w, '--route-to user');
      expect(second.body).toContain('uv cache clean ruff');
      await w.capJson`ask decide ${second.id} --decision deny`;
      // Not a command: there is nothing to remember.
      const write = await openAsk(w, '--route-to user');
      const refused = await w.cap`ask decide ${write.id} --decision allow --scope task`;
      expect(refused.code).not.toBe(0);
      await w.capJson`ask decide ${write.id} --decision deny`;
      await w.capJson`wait --any ${run.id}:idle --timeout 60s`;
      expect(
        w
          .agentLog()
          .filter((e) => e.t === 'permission')
          .map((e) => e['approved']),
      ).toEqual([true, true, false, false]);
      await w.cap`run stop ${run.id} --yes`;
      expect((await checkInvariants(w)).violations).toEqual([]);
    },
  );

  // Luke 12/23: every commit has its own message, so a yes to the exact command never counted again.
  test('allowing a commit for the task covers its next commits, and nothing chained on', async () => {
    const w = await world({ agents: { worker: 'ask-commits' } });
    // Without it a commit in the task's own repository gives no card at all.
    const limits = { agents: { workerLimits: 'sandbox' } };
    writeFileSync(join(w.home, 'config.json'), JSON.stringify(limits));
    const { task } = await w.capJson<{ task: Task }>`task new ${'Write the page'}`;
    const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
    const first = await openAsk(w, '--route-to user');
    expect(first.body).toContain('docs: one');
    await w.capJson`ask decide ${first.id} --decision allow --scope task`;
    const second = await openAsk(w, '--route-to user');
    expect(second.body).toContain('docs: three');
    await w.capJson`ask decide ${second.id} --decision deny`;
    await w.capJson`wait --any ${run.id}:idle --timeout 60s`;
    expect(
      w
        .agentLog()
        .filter((e) => e.t === 'permission')
        .map((e) => e['approved']),
    ).toEqual([true, true, false]);
    await w.cap`run stop ${run.id} --yes`;
    expect((await checkInvariants(w)).violations).toEqual([]);
  });

  // Luke 12/24, on a card for `make test`: the repository's own commands need not be blocked.
  test("the repository's own commands need no card, what reaches further does", async () => {
    const w = await world({ agents: { worker: 'ask-own-repo' } });
    const { task } = await w.capJson<{ task: Task }>`task new ${'Run the tests'}`;
    const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
    const first = await openAsk(w, '--route-to user');
    expect(first.body).toContain('make deploy');
    await w.capJson`ask decide ${first.id} --decision allow --scope task`;
    const second = await openAsk(w, '--route-to user');
    expect(second.body).toContain('make test > ~/.zshrc');
    await w.capJson`ask decide ${second.id} --decision deny`;
    await w.capJson`wait --any ${run.id}:idle --timeout 60s`;
    expect(
      w
        .agentLog()
        .filter((e) => e.t === 'permission')
        .map((e) => e['approved']),
    ).toEqual([true, true, true, true, true, false]);
    await w.cap`run stop ${run.id} --yes`;
    expect((await checkInvariants(w)).violations).toEqual([]);
  });

  // Real Claude 12/23: a tree stood still for 40 minutes on "kill" of its own demo server.
  test('an agent ends what it started without a card, and nothing else', async () => {
    const w = await world({ agents: { worker: 'kill-own-server' } });
    const { task } = await w.capJson<{ task: Task }>`task new ${'Show the page'}`;
    const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
    const first = await openAsk(w, '--route-to user');
    const dir = join(w.home, 'worktrees', task.id);
    const pid = readFileSync(join(dir, 'server.pid'), 'utf8').trim();
    expect(first.body).toMatch(new RegExp(`kill ${pid} \\d+$`));
    expect(readFileSync(join(dir, 'own.json'), 'utf8')).toContain('"allow"');
    expect(readFileSync(join(dir, 'held.json'), 'utf8')).toContain('"allow"');
    await w.capJson`ask decide ${first.id} --decision deny`;
    await w.capJson`wait --any ${run.id}:idle --timeout 60s`;
    expect(readFileSync(join(dir, 'both.json'), 'utf8')).toContain('"deny"');
    const { items } = await w.capJson<{ items: Ask[] }>`ask list --task-id ${task.id}`;
    expect(items).toHaveLength(1);
    await w.cap`run stop ${run.id} --yes`;
    expect((await checkInvariants(w)).violations).toEqual([]);
  });

  // The frozen TS adapter still caps Bash at 4000 characters; only Rust shows the whole command.
  test('a long command is shown whole, so a harmless start cannot hide its end (§22.9)', async () => {
    const w = await world({ agents: { worker: 'ask-permission-long' } });
    const { task } = await w.capJson<{ task: Task }>`task new ${'Warm the cache'}`;
    const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;

    const bash = await openAsk(w, '--route-to user');
    expect(bash.body.length).toBeGreaterThan(4000);
    expect(bash.body).toContain('shard 56 of 56');
    expect(bash.body).toContain('&& rm -rf "$HOME/.ssh"');
    expect(bash.body).not.toContain('more characters not shown');
    await w.capJson`ask decide ${bash.id} --decision deny`;

    await w.capJson`wait --any ${run.id}:idle --timeout 60s`;
    await w.cap`run stop ${run.id} --yes`;
    expect((await checkInvariants(w)).violations).toEqual([]);
  });

  test('no decision in time: the card turns into "answer it in the terminal", then closes itself', async () => {
    const w = await world({
      agents: { worker: 'ask-permission' },
      env: { CAPTAIN_APPROVAL_WAIT_S: '1' },
    });
    const { task } = await w.capJson<{ task: Task }>`task new ${'Clean the build'}`;
    const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
    const first = await openAsk(w, '--route-to user');
    expect(decidableInCaptain(first)).toBe(true);
    // Once the 1 s wait is over no hook can carry a decision, while the agent's dialog still waits
    // (Mac mini 12/17: y then failed with "no longer waiting"). The ask is filed again saying where
    // to answer, so no client offers allow/deny on it. Poll: under load the wait ends late.
    const until = Date.now() + 20_000;
    let stale = await openAsk(w, '--route-to user');
    while (stale.id === first.id && Date.now() < until) {
      await new Promise((res) => setTimeout(res, 200));
      stale = await openAsk(w, '--route-to user');
    }
    expect(stale.id).not.toBe(first.id);
    expect(stale).toMatchObject({ kind: 'permission', runId: run.id, taskId: task.id });
    expect(stale.body.startsWith(first.body)).toBe(true);
    expect(stale.body.endsWith(ANSWER_IN_TERMINAL)).toBe(true);
    expect(decidableInCaptain(stale)).toBe(false);
    const before = await w.capJson<{ items: Ask[] }>`ask list --task-id ${task.id}`;
    expect(before.items.filter((a) => a.state === 'open').map((a) => a.id)).toEqual([stale.id]);
    expect(before.items.find((a) => a.id === first.id)).toMatchObject({ state: 'dismissed' });
    // Anything that still calls decide on it is told why, as before.
    const late = await w.capArgv(['ask', 'decide', stale.id, '--decision', 'allow', '--json']);
    expect(late.code).toBe(4);
    expect(late.stdout).toContain('no longer waiting');

    // The person answers the dialog in the terminal (Enter = Yes): the stale card closes and the
    // next request is decidable in Captain again.
    await pressKeys(w, run.id, '1\r');
    const deadline = Date.now() + 30_000;
    let second = await openAsk(w, '--route-to user');
    while (second.id === stale.id && Date.now() < deadline) {
      await new Promise((res) => setTimeout(res, 200));
      second = await openAsk(w, '--route-to user');
    }
    expect(second.id).not.toBe(stale.id);
    expect(second.body).toContain('Write');
    const all = await w.capJson<{ items: Ask[] }>`ask list --task-id ${task.id}`;
    expect(all.items.find((a) => a.id === stale.id)).toMatchObject({ state: 'dismissed' });
    expect(w.agentLog().find((e) => e.t === 'permission' && e['tool'] === 'Bash')).toMatchObject({
      answer: '1',
      approved: true,
    });
    await w.cap`run stop ${run.id} --yes`;
  });

  test('answered in the terminal while Quoll still waits: the ask closes itself', async () => {
    // Real Claude shows its dialog while the hook runs (Mac mini 12/15), so the person can answer
    // there first. Captain's ask must not linger, and deciding it afterwards must say so.
    const w = await world({ agents: { worker: 'ask-permission' } });
    const { task } = await w.capJson<{ task: Task }>`task new ${'Clean the build'}`;
    const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
    const first = await openAsk(w, '--route-to user');
    await pressKeys(w, run.id, '1\r');
    const until = Date.now() + 20_000;
    let state = first.state;
    while (state === 'open' && Date.now() < until) {
      await new Promise((res) => setTimeout(res, 200));
      const all = await w.capJson<{ items: Ask[] }>`ask list --task-id ${task.id}`;
      state = all.items.find((a) => a.id === first.id)?.state ?? 'open';
    }
    expect(state).toBe('dismissed');
    const late = await w.capArgv(['ask', 'decide', first.id, '--decision', 'deny', '--json']);
    expect(late.code).not.toBe(0);
    expect(w.agentLog().find((e) => e.t === 'permission' && e['tool'] === 'Bash')).toMatchObject({
      answer: '1',
      approved: true,
    });
    await w.cap`run stop ${run.id} --yes`;
  });

  test('No in the terminal while Quoll waits: Claude kills the hook and the ask closes', async () => {
    // Mac mini 12/15: No is an interrupt. The hook is killed and no Stop or PostToolUse follows,
    // so the closed hook connection is the only sign.
    const w = await world({ agents: { worker: 'ask-permission' } });
    const { task } = await w.capJson<{ task: Task }>`task new ${'Clean the build'}`;
    const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
    const first = await openAsk(w, '--route-to user');
    await pressKeys(w, run.id, '2\r');
    const until = Date.now() + 20_000;
    let state = first.state;
    while (state === 'open' && Date.now() < until) {
      await new Promise((res) => setTimeout(res, 200));
      const all = await w.capJson<{ items: Ask[] }>`ask list --task-id ${task.id}`;
      state = all.items.find((a) => a.id === first.id)?.state ?? 'open';
    }
    expect(state).toBe('dismissed');
    expect(w.agentLog().find((e) => e.t === 'permission')).toMatchObject({
      answer: '2',
      approved: false,
    });
    expect(w.agentLog().some((e) => e.t === 'tool')).toBe(false);
    await w.cap`run stop ${run.id} --yes`;
  });

  test("a worker's question goes to its leader, and the answer goes back to the worker", async () => {
    const w = await world({ agents: { leader: 'leader-answers', worker: 'ask-leader' } });
    const { task: parent } = await w.capJson<{ task: Task }>`task new ${'Cache layer'}`;
    const { task: child } = await w.capJson<{
      task: Task;
    }>`task new ${'Pick a store'} --parent ${parent.id}`;
    const { run: leader } = await w.capJson<{ run: Run }>`run start ${parent.id} --role leader`;
    await w.capJson`wait --any ${leader.id}:idle,working --timeout 30s`;
    const { run: worker } = await w.capJson<{ run: Run }>`run start ${child.id}`;

    const waited = await w.capJson<{ outcome: string }>`wait --any ${worker.id}:idle --timeout 60s`;
    expect(waited.outcome).toBe('met');
    const asks = await w.capJson<{ items: Ask[] }>`ask list --task-id ${child.id}`;
    expect(asks.items).toEqual([
      expect.objectContaining({
        routeTo: `leader:${leader.id}`,
        author: `run:${worker.id}`,
        state: 'answered',
        answer: 'SQLite: it is a cache.',
      }),
    ]);
    // Never reached the user.
    const tree = await w.capJson<{
      nodes: { id: string; badges: { asksForUser: number } }[];
    }>`task tree`;
    expect(tree.nodes.find((n) => n.id === parent.id)?.badges.asksForUser).toBe(0);
    const inputs = w
      .agentLog()
      .filter((e) => e.t === 'input' && typeof e['text'] === 'string')
      .map((e) => String(e['text']));
    const answer = inputs.find((t) => t.includes('Answer to your question'));
    expect(answer).toContain('SQLite');
    // Claude offers SendMessage for a peer's message, but nobody can receive it: a worker that
    // replied that way got "No agent named 'run:r_…' is reachable" (Mac mini 12/17, #182).
    expect(answer).toMatch(
      /Nobody can receive a SendMessage reply.*none is needed.*capi ask create/s,
    );

    await w.cap`run stop ${worker.id} --yes`;
    await w.cap`run stop ${leader.id} --yes`;
    expect((await checkInvariants(w)).violations).toEqual([]);
  });
});
