// An answer is recorded before the one who asked is told. A daemon that stopped in between forgot
// it: the card was gone and nobody had heard (exploratory test, 12/24).
import type { Ask, Task } from '@captain/protocol';
import { afterEach, describe, test } from 'vitest';
import {
  asCaptain,
  closeAllWorlds,
  realDaemonAvailable,
  world,
  type World,
} from '../../harness.ts';

afterEach(closeAllWorlds);

async function until(what: string, fn: () => Promise<boolean>): Promise<void> {
  const end = Date.now() + 30_000;
  while (!(await fn())) {
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await new Promise((r) => setTimeout(r, 100));
  }
}

/** Answers the only open question; the daemon goes away at once and another one starts. */
async function answerAndRestart(
  w: World,
  how: 'stop' | 'kill9',
  words = /Answer to your question [^]*Tailscale/,
): Promise<void> {
  const open = async () => (await w.capJson<{ items: Ask[] }>`ask list --state open`).items;
  await until('the question', async () => (await open()).length === 1);
  // The one who asks ends its turn.
  await new Promise((r) => setTimeout(r, 1500));
  const [ask] = await open();
  await w.capJson`ask answer ${ask?.id ?? ''} --text ${'Tailscale'}`;
  await w.daemon[how]();
  await w.daemon.start();
  const heard = () => w.agentLog().some((e) => e.t === 'input' && words.test(String(e['text'])));
  await until('the answer to arrive', () => Promise.resolve(heard()));
}

describe.skipIf(!realDaemonAvailable())(
  'the daemon goes away right after an answer',
  { timeout: 90_000 },
  () => {
    test.each(['stop', 'kill9'] as const)('Quoll still hears it (%s)', async (how) => {
      const w = await world({ agents: { captain: 'captain-asks' } });
      await w.capJson`captain send ${'need a decision'}`;
      await answerAndRestart(w, how);
    });

    test.each(['stop', 'kill9'] as const)('the agent that asked does too (%s)', async (how) => {
      const w = await world({ agents: { worker: 'asks-and-stops' } });
      const { task } = await w.capJson<{
        task: Task;
      }>`task new VPN --phase approved --brief b --acceptance a`;
      await w.capJson`run start ${task.id}`;
      await answerAndRestart(w, how);
    });

    test.each(['stop', 'kill9'] as const)('a plan sent back keeps its note (%s)', async (how) => {
      const w = await world({ agents: { captain: 'captain-exec' } });
      await asCaptain(
        w,
        'R=$(capi task new VPN --json | node "$FAKE_AGENT_DIR/jget.ts" data.task.id) && capi task new Pick --parent "$R" --brief b --acceptance a --json && capi plan prose "$R" --prose "One step." --expect-version 0 --json && capi plan submit "$R" --json',
      );
      await answerAndRestart(w, how, /\[plan sent back\][^]*Tailscale/);
    });
  },
);
