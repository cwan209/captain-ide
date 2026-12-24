// The verifier follows `agents.workerLimits` (12/23): by default its commands are judged by auto mode
// alone (12/24), so that it can run what the worker ran. It never gets the edit tools or a list
// of refused commands shorter than before. Rust only: the TS daemon is frozen.
import { writeFileSync } from 'node:fs';
import { join } from 'node:path';
import type { Ask, Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, realDaemonAvailable, world } from '../../harness.ts';
import { until } from '../m3/live-tree.ts';

afterEach(closeAllWorlds);

async function verifierArgs(config?: object): Promise<string[]> {
  const w = await world({
    agents: { worker: 'commit-task', verifier: 'verify-pass' },
    env: { CAPTAIN_AUTO_VERIFY: '1' },
  });
  if (config) writeFileSync(join(w.home, 'config.json'), JSON.stringify(config));
  const { task } = await w.capJson<{
    task: Task;
  }>`task new ${'Write a file'} --phase approved --brief ${'write a file'} --acceptance ${'file exists'}`;
  await w.capJson<{ run: Run }>`run start ${task.id}`;
  let verifier: Run | undefined;
  await until(
    'the verifier to start',
    async () => {
      const { items } = await w.capJson<{ items: Run[] }>`run list --limit 200`;
      verifier = items.find((r) => r.taskId === task.id && r.role === 'verifier');
      return w.agentLog().some((e) => e.t === 'start' && e['runId'] === verifier?.id);
    },
    60_000,
  );
  const start = w.agentLog().find((e) => e.t === 'start' && e['runId'] === verifier?.id);
  return (start?.['args'] ?? []) as string[];
}

describe.skipIf(!realDaemonAvailable())('a verifier and workerLimits', () => {
  test('auto mode judges its commands by default, the old limits come back on request', async () => {
    const [loose, strict] = await Promise.all([
      verifierArgs(),
      verifierArgs({ agents: { workerLimits: 'sandbox' } }),
    ]);
    expect(loose).not.toContain('Bash');
    expect(strict).toContain('Bash');
    for (const args of [loose, strict]) {
      const denied = args.slice(args.indexOf('--disallowedTools'));
      expect(denied).toEqual(
        expect.arrayContaining(['Edit', 'Write', 'Bash(*--no-verify*)', 'Bash(sudo *)']),
      );
    }
  }, 90_000);

  // Luke 12/24: a check that could not run `make test` sent good work back to its worker.
  test.each(['auto', 'personal'])(
    "with %s it runs the repository's own tests outside, and never asks",
    async (workerLimits) => {
      const w = await world({
        agents: { worker: 'commit-task', verifier: 'verify-outside' },
        env: { CAPTAIN_AUTO_VERIFY: '1' },
      });
      writeFileSync(join(w.home, 'config.json'), JSON.stringify({ agents: { workerLimits } }));
      const { task } = await w.capJson<{
        task: Task;
      }>`task new ${'Write a file'} --phase approved --brief ${'write a file'} --acceptance ${'file exists'}`;
      await w.capJson<{ run: Run }>`run start ${task.id}`;
      const answers = () => w.agentLog().filter((e) => e.t === 'permission');
      await until(
        'both requests to be answered',
        () => Promise.resolve(answers().length === 2),
        60_000,
      );
      expect(answers().map((e) => e['approved'])).toEqual([true, false]);
      const { items } = await w.capJson<{ items: Ask[] }>`ask list --task-id ${task.id}`;
      expect(items.filter((a) => a.kind === 'permission')).toEqual([]);
    },
    90_000,
  );
});
