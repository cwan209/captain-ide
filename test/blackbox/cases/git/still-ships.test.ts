// Exploratory V7 (12/22): a finished subtask that was cancelled or deleted before its tree shipped
// still landed on main, and nothing said so. Captain leaves the changes in, and says how to take
// them out.
import { execFileSync } from 'node:child_process';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, IMPL, realDaemonAvailable, world } from '../../harness.ts';
import { approve, approvedTree, node, until } from '../m3/live-tree.ts';

afterEach(closeAllWorlds);

// The person runs the command with their own git identity; CI's runner has none.
const PERSON = {
  ...process.env,
  GIT_AUTHOR_NAME: 't',
  GIT_AUTHOR_EMAIL: 't@example.com',
  GIT_COMMITTER_NAME: 't',
  GIT_COMMITTER_EMAIL: 't@example.com',
};

interface StillShips {
  taskId: string;
  branch: string;
  undo: string;
}

describe.skipIf(!realDaemonAvailable() || IMPL !== 'rust')(
  'a finished subtask that goes away before its tree ships',
  { timeout: 120_000 },
  () => {
    test.each(['cancel', 'delete'] as const)('%s says that its changes stay', async (how) => {
      const w = await world({
        agents: { worker: 'commit-task', leader: 'idle', verifier: 'verify-pass' },
        env: { CAPTAIN_AUTO_VERIFY: '1', CAPTAIN_SCHEDULER: '1' },
      });
      const { root, kids } = await approvedTree(w, ['A']);
      const a = String(kids['A']?.id);
      await approve(w, root);
      const files = () =>
        execFileSync('git', ['ls-tree', '--name-only', `captain/${root.id}`], {
          cwd: w.repo,
          encoding: 'utf8',
          stdio: 'pipe',
        });
      await until('A to be merged into its parent', async () => {
        if ((await node(w, a)).intent !== 'done') return false;
        return files().includes(`${a}.txt`);
      });

      const v = String((await node(w, a)).version);
      const args =
        how === 'cancel'
          ? ['task', 'set', a, '--intent', 'cancelled', '--expect-version', v]
          : ['task', 'delete', a, '--yes'];
      const dry = await w.capArgv([...args, '--dry-run', '--json']);
      const seen = JSON.parse(dry.stdout) as { data: { stillShips: StillShips } };
      expect(seen.data.stillShips).toMatchObject({
        taskId: root.id,
        branch: `captain/${root.id}`,
      });
      const done = await w.capArgv(args);
      expect(done.code).toBe(0);
      expect(done.stdout).toContain('revert --no-edit -m 1');

      const history = (await w.capJson<{ items: { text: string }[] }>`task history ${root.id}`)
        .items;
      expect(
        history.filter((i) => i.text.includes('ship with it. To take them out: ')),
      ).toHaveLength(1);
      expect(files()).toContain(`${a}.txt`);
      execFileSync('sh', ['-c', seen.data.stillShips.undo], { env: PERSON, stdio: 'pipe' });
      expect(files()).not.toContain(`${a}.txt`);
    });
  },
);
