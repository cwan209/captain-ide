// The verifier follows `agents.workerLimits` (12/23): by default its commands are judged by auto mode in
// a loose sandbox, so that it can build and fetch dependencies. It never gets the edit tools or a list
// of refused commands shorter than before. Rust only: the TS daemon is frozen.
import { writeFileSync } from 'node:fs';
import { join } from 'node:path';
import type { Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { IMPL, closeAllWorlds, realDaemonAvailable, world } from '../../harness.ts';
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

describe.skipIf(!realDaemonAvailable() || IMPL !== 'rust')('a verifier and workerLimits', () => {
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
});
