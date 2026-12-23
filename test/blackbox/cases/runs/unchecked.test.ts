// Exploratory I88 (12/23): behind a gateway that drops auto mode's safety check, Claude refuses what
// agents run and tells only them. The person saw workers that just stopped. Rust only.
import type { Ask } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';
import { sleep, until } from '../m3/live-tree.ts';

afterEach(closeAllWorlds);

const LEAD = 'Claude Code refuses what agents want to run';

const cards = async (w: World) =>
  (await w.capJson<{ items: Ask[] }>`ask list --state open`).items.filter((a) =>
    a.body.startsWith(LEAD),
  );

async function start(w: World, title: string): Promise<void> {
  const { task } = await w.capJson<{ task: { id: string } }>`task create --title ${title}`;
  await w.capJson`run start ${task.id}`;
}

describe.skipIf(!realDaemonAvailable())('no safety check', { timeout: 60_000 }, () => {
  test('one card for all agents says why and what to change', async () => {
    const w = await world({ agents: { worker: 'unchecked' } });
    await start(w, 'one');
    await until('a card', async () => (await cards(w)).length > 0);
    await start(w, 'two');
    await sleep(3000);
    const [card, ...more] = await cards(w);
    expect(more).toHaveLength(0);
    expect(card?.body).toContain('"permissionMode": "acceptEdits"');
  });

  test('no card for an agent whose commands run', async () => {
    const w = await world({ agents: { worker: 'commit-task' } });
    await start(w, 'one');
    await sleep(4000);
    expect(await cards(w)).toHaveLength(0);
  });
});
