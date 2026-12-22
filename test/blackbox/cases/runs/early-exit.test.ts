// Exploratory U17 (12/22): Claude ended as soon as it was started (too old, or it crashes). The run
// went to exited, the task stayed in todo and nothing said so. Rust only.
import { mkdtempSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import type { Ask, Run } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import {
  FAKE_AGENT,
  IMPL,
  closeAllWorlds,
  realDaemonAvailable,
  world,
  type World,
} from '../../harness.ts';
import { checkInvariants } from '../../invariants.ts';
import { approve, approvedTree, node, release, sleep, until, working } from '../m3/live-tree.ts';

afterEach(closeAllWorlds);

const openAsks = async (w: World) =>
  (await w.capJson<{ items: Ask[] }>`ask list --state open`).items;

/** An agent program that refuses its arguments until `fixed` exists. */
function oldAgent(): { entry: string; fix: () => void } {
  const dir = mkdtempSync(join(tmpdir(), 'old-agent-'));
  const entry = join(dir, 'main.ts');
  const fixed = join(dir, 'fixed');
  writeFileSync(
    entry,
    `import { existsSync } from 'node:fs';
if (!existsSync(${JSON.stringify(fixed)})) {
  console.error("error: unknown option '--messaging-socket-path'");
  process.exit(1);
}
await import(${JSON.stringify(FAKE_AGENT)});
`,
  );
  return {
    entry,
    fix: () => {
      writeFileSync(fixed, '');
    },
  };
}

describe.skipIf(!realDaemonAvailable() || IMPL !== 'rust')(
  'an agent that ends as soon as it starts',
  { timeout: 120_000 },
  () => {
    test('one card for all of it, and everything goes on once it works', async () => {
      const { entry, fix } = oldAgent();
      const w = await world({
        agents: { worker: 'gated-commit', leader: 'idle', verifier: 'verify-pass' },
        env: {
          CAPTAIN_TEST_FAKE_AGENT: entry,
          CAPTAIN_SCHEDULER: '1',
          CAPTAIN_AUTO_VERIFY: '1',
          CAPTAIN_STALL_WATCH: '1',
          CAPTAIN_STALL_SECONDS: '2',
        },
      });
      const { root, kids } = await approvedTree(w, ['A', 'B', 'C']);
      const ids = Object.values(kids).map((t) => t.id);
      await approve(w, root);
      await until('a card', async () => (await openAsks(w)).length > 0);
      await sleep(5000);
      const cards = await openAsks(w);
      expect(cards.map((c) => c.body)).toHaveLength(1);
      expect(cards[0]).toMatchObject({ kind: 'stuck', routeTo: 'user' });
      expect(cards[0]?.body).toMatch(
        /^Claude ended right after it started on ".+" \(exit code 1\)/,
      );
      expect(cards[0]?.body).toContain("error: unknown option '--messaging-socket-path'");
      // Those already on their way when the first one ended, no more.
      const tried = (await w.capJson<{ items: Run[] }>`run list`).items.length;
      await sleep(3000);
      expect((await w.capJson<{ items: Run[] }>`run list`).items).toHaveLength(tried);

      fix();
      await w.capJson`run start ${ids[0] ?? ''}`;
      for (const id of ids) {
        await until('its worker', () => working(w, id));
        release(w, id);
      }
      await until('done', async () => (await node(w, root.id)).intent === 'done', 60_000);
      expect(await openAsks(w)).toEqual([]);
      expect((await checkInvariants(w)).violations).toEqual([]);
    });
  },
);
