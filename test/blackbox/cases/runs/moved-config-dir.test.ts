// 12/23: a newer build was started another way (by the app instead of a terminal) and no longer had
// $CLAUDE_CONFIG_DIR. Claude looked for the sessions in its default directory, found none, and every
// agent lost its conversation. The daemon now brings each session along.
import { mkdtempSync, realpathSync, rmSync } from 'node:fs';
import { join } from 'node:path';
import type { Ask, Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, IMPL, realDaemonAvailable, world, type World } from '../../harness.ts';

const made: string[] = [];
afterEach(async () => {
  await closeAllWorlds();
  for (const d of made.splice(0)) rmSync(d, { recursive: true, force: true });
});

const runs = async (w: World): Promise<Run[]> =>
  (await w.capJson<{ items: Run[] }>`run list --limit 100`).items;

describe.skipIf(!realDaemonAvailable() || IMPL !== 'rust')('another CLAUDE_CONFIG_DIR', () => {
  test(
    'a restart without it, and one back again, keep the session',
    { timeout: 90_000 },
    async () => {
      const dir = realpathSync(mkdtempSync('/tmp/cpt-bb-moved-'));
      made.push(dir);
      const w = await world({
        agents: { worker: 'answer' },
        env: { FAKE_AGENT_CLAUDE_LOG: '1', CLAUDE_CONFIG_DIR: join(dir, 'work') },
      });
      const { task } = await w.capJson<{ task: Task }>`task new ${'Keep going'}`;
      let { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
      await w.capJson`wait --any ${run.id}:idle --timeout 30s`;

      for (const change of ['', join(dir, 'work')]) {
        await w.daemon.stop();
        await w.daemon.start({ CLAUDE_CONFIG_DIR: change });
        const next = (await runs(w)).find((r) => r.resumedFrom === run.id);
        expect(next).toMatchObject({ sessionRef: run.sessionRef, taskId: task.id });
        await w.capJson`wait --any ${next?.id ?? ''}:idle --timeout 30s`;
        if (next) run = next;
      }
      // Two restarts, two resumed runs: no session was given up for a fresh one.
      expect(await runs(w)).toHaveLength(3);
      const asks = (await w.capJson<{ items: Ask[] }>`ask list`).items;
      expect(asks.filter((a) => a.body.includes('could not resume'))).toEqual([]);
    },
  );
});
