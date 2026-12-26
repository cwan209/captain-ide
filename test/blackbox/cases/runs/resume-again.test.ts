// 12/23: after a restart Claude ended soon after its session was resumed, and at that first early end
// each agent was started over without its conversation, whatever the reason. Only a session that
// Claude says it does not have is given up at once; else the same one is opened again.
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import type { Ask, Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';
import { pathWithSlowPs } from '../../slow-ps.ts';
import { node, setIntent } from '../m3/live-tree.ts';

const FAKE_AGENT = resolve(dirname(fileURLToPath(import.meta.url)), '../../../fake-agent/main.ts');
const made: string[] = [];
afterEach(async () => {
  await closeAllWorlds();
  for (const d of made.splice(0)) rmSync(d, { recursive: true, force: true });
});

/** The fake agent, whose next `fail(n)` resumes end at once with an error. */
function flaky(): { entry: string; fail: (n: number) => void } {
  const dir = mkdtempSync(join(tmpdir(), 'cpt-bb-flaky-'));
  made.push(dir);
  const left = join(dir, 'left');
  const fail = (n: number) => {
    writeFileSync(left, String(n));
  };
  fail(0);
  const entry = join(dir, 'main.ts');
  writeFileSync(
    entry,
    `import { readFileSync, writeFileSync } from 'node:fs';
const left = Number(readFileSync(${JSON.stringify(left)}, 'utf8'));
if (process.argv.includes('--resume') && left > 0) {
  writeFileSync(${JSON.stringify(left)}, String(left - 1));
  console.error('Error: something was not ready');
  process.exit(1);
}
await import(${JSON.stringify(FAKE_AGENT)});
`,
  );
  return { entry, fail };
}

const runs = async (w: World): Promise<Run[]> =>
  (await w.capJson<{ items: Run[] }>`run list --limit 100`).items;
const freshCards = async (w: World): Promise<Ask[]> =>
  (await w.capJson<{ items: Ask[] }>`ask list`).items.filter((a) =>
    a.body.includes('could not resume its session'),
  );

async function live(w: World, task: Task): Promise<Run> {
  for (let i = 0; i < 100; i++) {
    const up = (await runs(w)).find((r) => r.taskId === task.id && r.state === 'idle');
    if (up) return up;
    await new Promise((r) => setTimeout(r, 200));
  }
  throw new Error(`no idle run: ${JSON.stringify(await runs(w))}`);
}

async function restarted(failures: number, pauseMs: string, more: Record<string, string> = {}) {
  const agent = flaky();
  const w = await world({
    agents: { worker: 'answer' },
    env: {
      CAPTAIN_TEST_FAKE_AGENT: agent.entry,
      CAPTAIN_TEST_RESUME_AGAIN_MS: pauseMs,
      FAKE_AGENT_CLAUDE_LOG: '1',
      ...more,
    },
  });
  const { task } = await w.capJson<{ task: Task }>`task new ${'Keep going'}`;
  const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
  await w.capJson`wait --any ${run.id}:idle --timeout 30s`;
  agent.fail(failures);
  await w.daemon.stop();
  await w.daemon.start();
  return { w, task, run };
}

describe.skipIf(!realDaemonAvailable())(
  'a resumed run that ends at once',
  { timeout: 90_000 },
  () => {
    test('its session is opened again: nothing lost, nothing to ask', async () => {
      const { w, task, run } = await restarted(2, '300');
      expect(await live(w, task)).toMatchObject({ sessionRef: run.sessionRef });
      expect(await freshCards(w)).toEqual([]);
    });

    test('another restart during the pause goes on with the same session', async () => {
      const { w, task, run } = await restarted(1, '60000');
      for (let i = 0; i < 50; i++) {
        if ((await runs(w)).some((r) => r.state === 'queued')) break;
        await new Promise((r) => setTimeout(r, 200));
      }
      await w.daemon.stop();
      await w.daemon.start();
      expect(await live(w, task)).toMatchObject({ sessionRef: run.sessionRef });
      expect(await freshCards(w)).toEqual([]);
    });

    test('it never opens: a new session, told where the conversation is', async () => {
      const { w, task, run } = await restarted(100, '100');
      const up = await live(w, task);
      expect(up.sessionRef).not.toBe(run.sessionRef);
      expect(await freshCards(w)).toEqual([]);
      const brief = w
        .agentLog()
        .filter((e) => e.t === 'input')
        .map((e) => String(e['text']))
        .at(-1);
      const path = /conversation is in (\S+\.jsonl)/.exec(brief ?? '')?.[1] ?? '';
      expect(readFileSync(path, 'utf8')).toContain(run.sessionRef);
    });

    // Exploratory test 12/26: "a fresh start failed too: run … was stopped before it started".
    test('it never opens, and the new session is stopped as it starts: nothing to ask', async () => {
      // Its row was `queued` for 60 ms only, which a busy machine did not see (CI, 12/26).
      const { w, task, run } = await restarted(100, '100', { PATH: pathWithSlowPs(1) });
      let fresh: Run | undefined;
      const end = Date.now() + 30_000;
      while (!fresh && Date.now() < end) {
        fresh = (await runs(w)).find(
          (r) => r.taskId === task.id && r.sessionRef !== run.sessionRef && r.state === 'queued',
        );
      }
      if (!fresh) throw new Error(`no new session: ${JSON.stringify(await runs(w))}`);
      await w.capJson`run stop ${fresh.id} --yes`;
      await new Promise((r) => setTimeout(r, 2000));
      expect((await runs(w)).find((r) => r.id === fresh.id)?.state).toBe('killed');
      expect(await freshCards(w)).toEqual([]);
    });

    test('handed over, and its conversation is gone: the task still waits for its check', async () => {
      const w = await world({ agents: { worker: 'answer' }, env: { FAKE_AGENT_CLAUDE_LOG: '1' } });
      const { task } = await w.capJson<{ task: Task }>`task new ${'Checked'} --phase approved`;
      const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
      await w.capJson`wait --any ${run.id}:idle --timeout 30s`;
      await setIntent(w, task.id, 'verify');
      await w.daemon.stop();
      rmSync(join(w.env['HOME'] ?? '', '.claude', 'projects'), { recursive: true });
      await w.daemon.start();
      expect((await live(w, task)).sessionRef).not.toBe(run.sessionRef);
      expect((await node(w, task.id)).intent).toBe('verify');
    });

    // Exploratory test 12/26: the card said that it forgot a conversation, where there had been none.
    test('killed before its agent said a word: a new session, and nothing to tell', async () => {
      const agent = flaky();
      const hang = join(dirname(agent.entry), 'hang');
      writeFileSync(hang, '');
      const main = readFileSync(agent.entry, 'utf8');
      writeFileSync(
        agent.entry,
        `import { existsSync } from 'node:fs';
while (existsSync(${JSON.stringify(hang)})) await new Promise((r) => setTimeout(r, 100));
${main}`,
      );
      const w = await world({
        agents: { worker: 'answer' },
        env: { CAPTAIN_TEST_FAKE_AGENT: agent.entry, FAKE_AGENT_CLAUDE_LOG: '1' },
      });
      const { task } = await w.capJson<{ task: Task }>`task new ${'Just begun'}`;
      const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
      await w.capJson`wait --any ${run.id}:starting --timeout 30s`;
      await w.daemon.kill9();
      rmSync(hang);
      await w.daemon.start();
      expect((await live(w, task)).sessionRef).not.toBe(run.sessionRef);
      expect(await freshCards(w)).toEqual([]);
    });

    test('several whose conversation is gone: one card names them all', async () => {
      const w = await world({ agents: { worker: 'answer' }, env: { FAKE_AGENT_CLAUDE_LOG: '1' } });
      const titles = ['First', 'Second', 'Third'];
      for (const t of titles) {
        const { task } = await w.capJson<{ task: Task }>`task new ${t}`;
        const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
        await w.capJson`wait --any ${run.id}:idle --timeout 30s`;
      }
      await w.daemon.stop();
      rmSync(join(w.env['HOME'] ?? '', '.claude', 'projects'), { recursive: true });
      await w.daemon.start();
      for (let i = 0; i < 100; i++) {
        if ((await runs(w)).filter((r) => r.state === 'idle').length === 3) break;
        await new Promise((r) => setTimeout(r, 200));
      }
      const cards = (await w.capJson<{ items: Ask[] }>`ask list --state open`).items;
      expect(cards).toHaveLength(1);
      expect(cards[0]?.body).toContain('3 agents could not resume their sessions');
      for (const t of titles) expect(cards[0]?.body).toContain(`"${t}"`);
    });
  },
);
