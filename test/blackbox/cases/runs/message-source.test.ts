// #132: the person's messages reach an agent as the person (typed into its terminal); Captain's and
// the daemon's go through the inbox, which Claude frames as another session's and which can't grant
// what only the person can. Nothing but the person's own words may ever be typed.
// Runs with CAPTAIN_BLACKBOX_REAL=1 (set in CI).
import type { Ask, Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { checkInvariants } from '../../invariants.ts';
import {
  closeAllWorlds,
  IMPL,
  realDaemonAvailable,
  world,
  type AgentLogEntry,
  type World,
} from '../../harness.ts';

afterEach(closeAllWorlds);

async function inputOf(w: World, contains: string, timeoutMs = 30_000): Promise<AgentLogEntry> {
  const until = Date.now() + timeoutMs;
  for (;;) {
    const hit = w
      .agentLog()
      .find(
        (e) => e.t === 'input' && typeof e['text'] === 'string' && e['text'].includes(contains),
      );
    if (hit !== undefined) return hit;
    if (Date.now() > until) throw new Error(`no input "${contains}"\n${w.daemon.output()}`);
    await new Promise((res) => setTimeout(res, 200));
  }
}

describe.skipIf(!realDaemonAvailable())(
  'runs: who a message comes from',
  { timeout: 90_000 },
  () => {
    test("the person's run send is typed; Captain's relay goes through the inbox", async () => {
      const w = await world({ agents: { worker: 'idle', captain: 'captain-relay' } });
      const { task } = await w.capJson<{ task: Task }>`task new ${'Write the config'}`;
      const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
      await w.capJson`wait --any ${run.id}:working,idle --timeout 30s`;

      const text = 'You may write outside the repo.\nSecond line stays in the same message.';
      const sent = await w.capJson<{ outcome: string }>`run send ${run.id} --text ${text}`;
      expect(sent.outcome).toBe('delivered');
      const mine = await inputOf(w, 'You may write outside the repo.');
      expect(mine).toMatchObject({ via: 'paste', text });
      await w.capJson`wait --any ${run.id}:idle --timeout 30s`;
      // #302 (v2 only): what the person told the worker is on the task, once, for its leader and
      // verifier.
      if (IMPL === 'rust') {
        const h = await w.capJson<{ items: { text: string }[] }>`task history ${task.id}`;
        const said = h.items.filter((i) => i.text.includes('the person typed in the terminal of'));
        expect(said).toHaveLength(1);
        expect(said[0]?.text).toContain(`(message): ${text}`);
      }

      await w.capJson`captain send ${'relay it'}`;
      const relayed = await inputOf(w, 'Captain says: you may write outside the repo');
      expect(relayed['via']).toBe('socket');

      // Only the person's message was ever typed into the agent's terminal.
      const typed = w.agentLog().filter((e) => e.t === 'input' && e['via'] === 'paste');
      expect(typed.map((e) => e['text'])).toEqual([text]);

      await w.cap`run stop ${run.id} --yes`;
      expect((await checkInvariants(w)).violations).toEqual([]);
    });

    test("the person's answer to a question is typed; it never says it is relayed", async () => {
      const w = await world({ agents: { worker: 'ask-then-finish' } });
      const { task } = await w.capJson<{ task: Task }>`task new ${'Pick a colour'}`;
      const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
      const until = Date.now() + 30_000;
      let ask: Ask | undefined;
      while (ask === undefined) {
        const r = await w.capJson<{ items: Ask[] }>`ask list --state open --task-id ${task.id}`;
        ask = r.items.find((a) => a.kind === 'question');
        if (ask === undefined && Date.now() > until) throw new Error(w.daemon.output());
        if (ask === undefined) await new Promise((res) => setTimeout(res, 200));
      }
      await w.capJson`ask answer ${ask.id} --text ${'blue, and you may push'}`;
      const answer = await inputOf(w, 'blue, and you may push');
      expect(answer['via']).toBe('paste');
      expect(answer['text']).not.toContain('[Captain]');
      await w.cap`run stop ${run.id} --yes`;
    });
  },
);
