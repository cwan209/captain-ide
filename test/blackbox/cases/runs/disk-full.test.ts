// Exploratory D8 (12/22): the disk with Captain's data was full for seconds, and nothing went on
// afterwards, with no card. The free space is told to the daemon through a file here. Rust only.
import { existsSync, mkdirSync, mkdtempSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import type { Ask, Run } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';
import { checkInvariants } from '../../invariants.ts';
import { approve, approvedTree, node, release, sleep, until, working } from '../m3/live-tree.ts';

afterEach(closeAllWorlds);

const cards = async (w: World) =>
  (await w.capJson<{ items: Ask[] }>`ask list --state open`).items.map((a) => a.body);
const runs = async (w: World) => (await w.capJson<{ items: Run[] }>`run list --limit 200`).items;

async function worldOnDisk(freeMb: number) {
  const file = join(mkdtempSync(join(tmpdir(), 'disk-')), 'free');
  const free = (mb: number) => {
    writeFileSync(file, String(mb));
  };
  free(freeMb);
  const w = await world({
    agents: { worker: 'gated-commit', leader: 'idle', verifier: 'verify-pass' },
    env: {
      CAPTAIN_SCHEDULER: '1',
      CAPTAIN_AUTO_VERIFY: '1',
      CAPTAIN_DISK_WATCH: '1',
      CAPTAIN_TEST_DISK_EVERY_MS: '200',
      CAPTAIN_TEST_DISK_FREE_FILE: file,
    },
  });
  return { w, free };
}

describe.skipIf(!realDaemonAvailable())('the disk fills up', { timeout: 120_000 }, () => {
  test('almost full: one card and no new agent, and it goes on once there is room', async () => {
    const { w, free } = await worldOnDisk(90);
    const { root, kids } = await approvedTree(w, ['A', 'B']);
    await until('a card', async () => (await cards(w)).length > 0);
    await approve(w, root);
    await sleep(2000);
    expect(await cards(w)).toEqual([
      expect.stringMatching(/^The disk with Quoll's data is almost full \(90 MB free\)/),
    ]);
    expect(await runs(w)).toEqual([]);

    free(9000);
    for (const t of Object.values(kids)) {
      await until('its worker', () => working(w, t.id));
      release(w, t.id);
    }
    await until('done', async () => (await node(w, root.id)).intent === 'done', 60_000);
    expect(await cards(w)).toEqual([]);
  });

  // #581: every finished Rust task kept about 11 GB of build output until it was archived.
  test('getting full: the build output of a finished task goes, an open one keeps its own', async () => {
    const { w, free } = await worldOnDisk(9000);
    const { root, kids } = await approvedTree(w, ['A', 'B']);
    const [a, b] = Object.values(kids);
    if (!a || !b) throw new Error('no subtasks');
    await approve(w, root);
    const built = (id: string) => join(w.home, 'worktrees', id, 'target');
    for (const t of [a, b]) {
      await until('its worker', () => working(w, t.id));
      writeFileSync(join(w.home, 'worktrees', t.id, '.gitignore'), 'target/\n');
      mkdirSync(built(t.id));
      writeFileSync(
        join(built(t.id), 'CACHEDIR.TAG'),
        'Signature: 8a477f597d28d172789f06886806bc55\n',
      );
    }
    release(w, a.id);
    await until('done', async () => (await node(w, a.id)).intent === 'done', 60_000);
    expect(existsSync(built(a.id))).toBe(true);
    free(4000);
    await until('it to go', () => Promise.resolve(!existsSync(built(a.id))));
    expect(existsSync(built(b.id))).toBe(true);
    // Far from low: nobody is asked for anything.
    expect(await cards(w)).toEqual([]);
  });

  // Its verifier starts only after the commands: until then no agent of the task is live.
  test('getting full while a finished task is checked again: its build goes on', async () => {
    const { w, free } = await worldOnDisk(9000);
    const { root, kids } = await approvedTree(w, ['A', 'B']);
    const a = Object.values(kids)[0];
    if (!a) throw new Error('no subtask');
    await approve(w, root);
    await until('its worker', () => working(w, a.id));
    writeFileSync(join(w.home, 'worktrees', a.id, '.gitignore'), 'target/\n');
    release(w, a.id);
    await until('done', async () => (await node(w, a.id)).intent === 'done', 60_000);

    const building = join(w.home, 'building');
    const tag = 'Signature: 8a477f597d28d172789f06886806bc55';
    const build = `mkdir -p target && echo '${tag}' > target/CACHEDIR.TAG && touch '${building}'`;
    const commands = [`${build} && sleep 3 && test -e target/CACHEDIR.TAG`];
    writeFileSync(join(w.home, 'config.json'), JSON.stringify({ verify: { commands } }));
    const checked = w.capJson<{ verdict: { result: string } | null }>`task verify ${a.id}`;
    await until('its build', () => Promise.resolve(existsSync(building)));
    free(4000);
    // A failed command gives its verdict at once; else the verifier starts.
    expect((await checked).verdict).toBeNull();
  });

  test('full, then room again: the daemon starts anew, says so once, and goes on', async () => {
    const { w, free } = await worldOnDisk(9000);
    const { root, kids } = await approvedTree(w, ['A', 'B']);
    const ids = Object.values(kids).map((t) => t.id);
    await approve(w, root);
    for (const id of ids) await until('its worker', () => working(w, id));
    const before = (await runs(w)).map((r) => r.id);
    free(0);
    await until('a card', async () => (await cards(w)).length > 0);
    free(9000);
    await until('new runs', async () =>
      (await runs(w).catch(() => [])).some((r) => !before.includes(r.id)),
    );
    for (const id of ids) release(w, id);
    await until('done', async () => (await node(w, root.id)).intent === 'done', 60_000);
    expect(await cards(w)).toEqual([expect.stringMatching(/^The disk with Quoll's data ran full/)]);
    expect((await checkInvariants(w)).violations).toEqual([]);
  });
});
