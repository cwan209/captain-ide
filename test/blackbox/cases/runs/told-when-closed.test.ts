// Exploratory 12/23: with the app closed the daemon has the app notify the person, but it did not
// hear of cards that its own start had made, nor of one that was waiting to be told when it ended.
// Safe mode, in which no agent works, was one of them.
import { chmodSync, existsSync, readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import type { Ask, Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';

afterEach(closeAllWorlds);

/** Stands in for the app that was opened here once and is closed now. */
function closedApp(w: World): () => string[] {
  const [app, told] = [join(w.home, 'app.sh'), join(w.home, 'told')];
  writeFileSync(app, `#!/bin/sh\nshift\nfor a; do echo "$a" >>'${told}'; echo "$a"; done\n`);
  chmodSync(app, 0o755);
  writeFileSync(join(w.home, 'desktop-app.json'), JSON.stringify({ program: app }));
  return () => (existsSync(told) ? readFileSync(told, 'utf8').trim().split('\n') : []);
}

async function until(what: string, fn: () => boolean, ms = 15_000): Promise<void> {
  const end = Date.now() + ms;
  while (!fn()) {
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await new Promise((r) => setTimeout(r, 100));
  }
}

describe.skipIf(!realDaemonAvailable())(
  'cards while the app is closed',
  { timeout: 120_000 },
  () => {
    test('safe mode after three crashes', async () => {
      const w = await world({
        agents: { worker: 'silent-work' },
        env: { CAPTAIN_NOTIFY_GATHER_S: '0.5', CAPTAIN_NOTIFY_PAUSE_S: '1' },
      });
      const told = closedApp(w);
      const { task } = await w.capJson<{ task: Task }>`task new ${'Mid-step'}`;
      await w.capJson`run start ${task.id}`;
      for (let i = 0; i < 3; i++) {
        const live = (await w.capJson<{ items: Run[] }>`run list --live`).items[0]?.id ?? '';
        await w.capJson`wait --any ${live}:working --timeout 30s`;
        await w.daemon.kill9();
        await w.daemon.start();
      }
      expect((await w.capJson<{ phase: string }>`status`).phase).toBe('safe_mode');
      const open = (await w.capJson<{ items: Ask[] }>`ask list --state open`).items;
      const card = open.find((a) => a.body.includes('safe mode'))?.id ?? 'no card';
      await until('the person to be told', () => told().includes(card));
    });

    test('a card from just before a restart, once', async () => {
      const w = await world({ env: { CAPTAIN_NOTIFY_GATHER_S: '2' } });
      const told = closedApp(w);
      const { ask } = await w.capJson<{ ask: Ask }>`ask create ${'Which port?'}`;
      await w.daemon.stop();
      expect(told()).toEqual([]);
      await w.daemon.start();
      await until('the person to be told', () => told().length > 0);
      await w.daemon.stop();
      await w.daemon.start();
      await new Promise((r) => setTimeout(r, 3000));
      expect(told()).toEqual([ask.id]);
    });
  },
);
