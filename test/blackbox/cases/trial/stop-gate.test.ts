// Exploratory HS110 (12/24): a team ran its tests in a Stop hook. A task waits for that hook since
// I97; an eval stopped the variant under it and judged the work the hook was about to send back.
import { execFileSync } from 'node:child_process';
import { writeFileSync } from 'node:fs';
import { join } from 'node:path';
import type { Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, realDaemonAvailable, world } from '../../harness.ts';

afterEach(closeAllWorlds);

describe.skipIf(!realDaemonAvailable())(
  'hooks at the end of a variant',
  { timeout: 90_000 },
  () => {
    test('a variant is judged with what they made its worker fix', async () => {
      const w = await world({
        agents: { worker_sonnet: 'trial-stop-gate', verifier: 'verify-pass' },
      });
      writeFileSync(
        join(w.home, 'config.json'),
        JSON.stringify({ verify: { commands: ['test -f work.txt'] } }),
      );
      const { task } = await w.capJson<{ task: Task }>`task new One --brief go --acceptance ok`;
      const started = await w.capJson<{
        trial: { id: string } | null;
      }>`trial start ${task.id} --variants ${'sonnet'} --budget ${'2'} --verifier ${'opus'}`;
      const id = started.trial?.id ?? '';
      const cond = JSON.stringify({ kind: 'trial', id, states: ['done', 'stopped'] });
      await w.capArgv(['wait', '--any', cond, '--timeout', '60s', '--json']);

      const view = await w.capJson<{
        state: string;
        variants: { outcome: string; verify: { verdict: string | null } }[];
      }>`trial show ${id}`;
      expect(view.state).toBe('done');
      expect(view.variants[0]).toMatchObject({ outcome: 'finished', verify: { verdict: 'pass' } });
      const files = execFileSync(
        'git',
        ['-C', w.repo, 'ls-tree', '--name-only', `captain/${task.id}-try-1`],
        { encoding: 'utf8' },
      );
      expect(files).toContain('fixed.txt');
    });
  },
);
