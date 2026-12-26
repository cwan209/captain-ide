// Exploratory test 12/26: Quoll was killed right after a task was opened again. The agent that builds
// on it heard nothing, went on by the old result, and nobody said so.
import { readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import type { Run, Task } from '@captain/protocol';
import { afterEach, expect, test } from 'vitest';
import { z } from 'zod';
import { closeAllWorlds, realDaemonAvailable, world } from '../../harness.ts';

afterEach(closeAllWorlds);

const Mark = z.object({ done: z.number() });

test.skipIf(!realDaemonAvailable())(
  'an agent hears after a restart what became of the task it builds on',
  { timeout: 90_000 },
  async () => {
    const w = await world({ agents: { worker: 'idle' }, env: { FAKE_AGENT_CLAUDE_LOG: '1' } });
    const make = async (title: string) =>
      (
        await w.capJson<{
          task: Task;
        }>`task new ${title} --phase approved --brief b --acceptance ok`
      ).task;
    const [first, next] = [await make('Export'), await make('Import')];
    const set = (intent: string, version: number) =>
      w.capJson<{
        task: Task;
      }>`task set ${first.id} --intent ${intent} --expect-version ${version}`;
    const { task: done } = await set('done', first.version);
    const { run } = await w.capJson<{ run: Run }>`run start ${next.id}`;
    await w.capJson`task block ${first.id} ${next.id}`;
    const told = () =>
      w.agentLog().filter((e) => e.t === 'input' && String(e['text']).includes('was opened again'));

    // The mark as it stood before the change: a daemon killed right after it leaves that.
    const file = join(w.home, 'redone-heard.json');
    const before = readFileSync(file, 'utf8');
    expect(Mark.parse(JSON.parse(before)).done).toBeGreaterThan(0);
    await set('todo', done.version);
    await expect.poll(() => told().length, { timeout: 20_000 }).toBe(1);
    // Read, so that it is not sent again for that reason.
    await w.capJson`wait --any ${run.id}:idle --timeout 30s`;
    await new Promise((r) => setTimeout(r, 1000));
    await w.daemon.kill9();
    writeFileSync(file, before);
    await w.daemon.start();
    await expect.poll(() => told().length, { timeout: 30_000 }).toBe(2);

    await expect
      .poll(() => Mark.parse(JSON.parse(readFileSync(file, 'utf8'))).done, { timeout: 10_000 })
      .toBeGreaterThan(Mark.parse(JSON.parse(before)).done);
  },
);
