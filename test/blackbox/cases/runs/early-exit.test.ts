// Exploratory U17 (12/22): Claude ended as soon as it was started (too old, or it crashes). The run
// went to exited, the task stayed in todo and nothing said so. Rust only.
import { mkdtempSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import type { Ask, Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import {
  FAKE_AGENT,
  closeAllWorlds,
  realDaemonAvailable,
  world,
  type World,
} from '../../harness.ts';
import { checkInvariants } from '../../invariants.ts';
import { approve, approvedTree, node, release, sleep, until } from '../m3/live-tree.ts';

afterEach(closeAllWorlds);

const openAsks = async (w: World) =>
  (await w.capJson<{ items: Ask[] }>`ask list --state open`).items;

/**
 * An agent program that refuses its arguments, until `fix` is called, in the directories whose path
 * contains `only` (all, when empty).
 */
function oldAgent(): { entry: string; only: (part: string) => void; fix: () => void } {
  const dir = mkdtempSync(join(tmpdir(), 'old-agent-'));
  const entry = join(dir, 'main.ts');
  const only = (part: string) => {
    writeFileSync(join(dir, 'only'), part);
  };
  only('');
  writeFileSync(
    entry,
    `import { readFileSync } from 'node:fs';
if (process.cwd().includes(readFileSync(${JSON.stringify(join(dir, 'only'))}, 'utf8'))) {
  console.error("error: unknown option '--messaging-socket-path'");
  process.exit(1);
}
await import(${JSON.stringify(FAKE_AGENT)});
`,
  );
  return {
    entry,
    only,
    fix: () => {
      only('no such directory');
    },
  };
}

const start = (entry: string) =>
  world({
    agents: { worker: 'gated-commit', leader: 'idle', verifier: 'verify-pass' },
    env: {
      CAPTAIN_TEST_FAKE_AGENT: entry,
      CAPTAIN_TEST_START_AGAIN_MS: '1500',
      CAPTAIN_SCHEDULER: '1',
      CAPTAIN_AUTO_VERIFY: '1',
      CAPTAIN_STALL_WATCH: '1',
      CAPTAIN_STALL_SECONDS: '2',
    },
  });

const tries = async (w: World) => (await w.capJson<{ items: Run[] }>`run list`).items.length;
const ids = (kids: Record<string, Task>) => Object.values(kids).map((t) => t.id);

async function finish(w: World, tree: { root: Task; kids: Record<string, Task> }): Promise<void> {
  for (const id of ids(tree.kids)) release(w, id);
  await until('done', async () => (await node(w, tree.root.id)).intent === 'done', 80_000);
}

describe.skipIf(!realDaemonAvailable())(
  'an agent that ends as soon as it starts',
  { timeout: 120_000 },
  () => {
    test('every one does: one card, a try now and then, and all goes on once it works', async () => {
      const { entry, fix } = oldAgent();
      const w = await start(entry);
      const tree = await approvedTree(w, ['A', 'B', 'C']);
      await approve(w, tree.root);
      await until('a card', async () => (await openAsks(w)).length > 0);
      await sleep(3000);
      const before = await tries(w);
      await sleep(6000);
      const cards = await openAsks(w);
      expect(cards.map((c) => c.body)).toHaveLength(1);
      expect(cards[0]).toMatchObject({ kind: 'stuck', routeTo: 'user' });
      expect(cards[0]?.body).toMatch(
        /^Claude ended right after it started on ".+" \(exit code 1\)/,
      );
      expect(cards[0]?.body).toContain("error: unknown option '--messaging-socket-path'");
      expect(cards[0]?.body).toContain('claude update');
      expect(cards[0]?.body).toContain('Captain starts no other agent until one works');
      // One try at a time, after growing pauses.
      const more = (await tries(w)) - before;
      expect(more).toBeGreaterThan(0);
      expect(more).toBeLessThan(4);

      fix();
      await finish(w, tree);
      expect(await openAsks(w)).toEqual([]);
      expect((await checkInvariants(w)).violations).toEqual([]);
    });

    // Exploratory R4 (12/22): a single failure stopped every other tree until a person acted.
    test('always one, on a task the person started: its card, and the others work on', async () => {
      const { entry, only } = oldAgent();
      const w = await start(entry);
      const { task } = await w.capJson<{
        task: Task;
      }>`task new ${'Bad'} --phase approved --brief b --acceptance a`;
      only(task.id);
      await w.cap`run start ${task.id}`;
      await until('a card', async () => (await openAsks(w)).length > 0);
      const tree = await approvedTree(w, ['A', 'B']);
      await approve(w, tree.root);
      await finish(w, tree);
      const cards = await openAsks(w);
      expect(cards).toHaveLength(1);
      expect(cards[0]).toMatchObject({ kind: 'stuck', taskId: task.id });
      expect(cards[0]?.body).toContain('Captain tries it again by itself');
    });

    test('once, on a subtask: tried again by itself, without a card', async () => {
      const { entry, only, fix } = oldAgent();
      const w = await start(entry);
      const tree = await approvedTree(w, ['A', 'B']);
      const [first = ''] = ids(tree.kids);
      only(first);
      await approve(w, tree.root);
      await until('its end', async () =>
        (await w.capJson<{ items: Run[] }>`run list`).items.some(
          (r) => r.taskId === first && r.state === 'exited',
        ),
      );
      fix();
      expect(await openAsks(w)).toEqual([]);
      await finish(w, tree);
      expect(await openAsks(w)).toEqual([]);
    });
  },
);
