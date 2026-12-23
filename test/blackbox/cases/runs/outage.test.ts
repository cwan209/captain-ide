// Exploratory I93 (12/23): after an outage of Claude's servers every agent sat at its prompt until
// the person told it to go on, one after the other. Rust only.
import type { Ask, Run } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';
import { sleep, until } from '../m3/live-tree.ts';

afterEach(closeAllWorlds);

const open = async (w: World) => (await w.capJson<{ items: Ask[] }>`ask list --state open`).items;

async function start(worker: string) {
  const w = await world({ agents: { worker }, env: { CAPTAIN_TEST_OUTAGE_MS: '1500' } });
  const { task } = await w.capJson<{ task: { id: string } }>`task create --title ${'one'}`;
  const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
  const state = async () => (await w.capJson<{ run: Run }>`run get ${run.id}`).run.state;
  await until('a card', async () => (await open(w)).length > 0);
  return { w, state };
}

describe.skipIf(!realDaemonAvailable())('an error of Claude', { timeout: 60_000 }, () => {
  test('that passes: the agent goes on by itself, with one card meanwhile', async () => {
    const { w, state } = await start('outage');
    const [card] = await open(w);
    expect(card?.body).toContain('Captain has it go on by itself');
    expect(card?.body).toContain('529 Overloaded');
    await until('the work', async () => (await state()) === 'idle', 20_000);
    await until('the card to close', async () => (await open(w)).length === 0);
    const { items } = await w.capJson<{ items: Ask[] }>`ask list`;
    expect(items.filter((a) => a.body.includes('529 Overloaded'))).toHaveLength(1);
  });

  test('that does not pass: the agent waits for the person', async () => {
    const { w, state } = await start('no-credit');
    await sleep(4000);
    expect(await state()).toBe('errored');
    const [card, ...more] = await open(w);
    expect(more).toHaveLength(0);
    expect(card?.body).toContain('Once the cause is gone');
  });
});
