// Exploratory D8 (12/22): the disk with Captain's data was full for seconds, and nothing went on
// afterwards, with no card. The free space is told to the daemon through a file here. Rust only.
import { existsSync, mkdirSync, mkdtempSync, rmdirSync, unlinkSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import type { Ask, Run } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';
import { checkInvariants } from '../../invariants.ts';
import {
  approve,
  approvedTree,
  node,
  release,
  setIntent,
  sleep,
  until,
  working,
} from '../m3/live-tree.ts';

afterEach(closeAllWorlds);

const cards = async (w: World) =>
  (await w.capJson<{ items: Ask[] }>`ask list --state open`).items.map((a) => a.body);
const runs = async (w: World) => (await w.capJson<{ items: Run[] }>`run list --limit 200`).items;

async function worldOnDisk(freeMb: number, worker = 'gated-commit', more = {}) {
  const file = join(mkdtempSync(join(tmpdir(), 'disk-')), 'free');
  const free = (mb: number) => {
    writeFileSync(file, String(mb));
  };
  free(freeMb);
  const w = await world({
    agents: { worker, leader: 'idle', verifier: 'verify-pass' },
    env: {
      CAPTAIN_SCHEDULER: '1',
      CAPTAIN_AUTO_VERIFY: '1',
      CAPTAIN_DISK_WATCH: '1',
      CAPTAIN_TEST_DISK_EVERY_MS: '200',
      CAPTAIN_TEST_DISK_FREE_FILE: file,
      ...more,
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
    const { w, free } = await worldOnDisk(90_000);
    // For whom git lists no untracked files, it named no ignored ones either (12/26).
    writeFileSync(join(w.home, '..', '.gitconfig'), '[status]\n\tshowUntrackedFiles = no\n');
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
    // Its files stay while someone works there, and the next look is ten minutes later.
    await until('its agents to be gone', async () =>
      (await runs(w)).every((r) => r.taskId !== a.id || r.endedAt !== null),
    );
    expect(existsSync(built(a.id))).toBe(true);
    // Room for about two more builds of a large Rust workspace.
    free(40_000);
    await until('it to go', () => Promise.resolve(!existsSync(built(a.id))));
    expect(existsSync(built(b.id))).toBe(true);
    // Far from low: nobody is asked for anything.
    expect(await cards(w)).toEqual([]);
  });

  // The guitar site, 12/25: 15 merged parts of a website kept 2.6 GB, with room on the disk.
  test('with room: a merged part gives up its build, and works when it is opened again', async () => {
    const { w } = await worldOnDisk(900_000, 'gated-commit', {
      CAPTAIN_TEST_MERGED_IDLE_MS: '1500',
    });
    const { root, kids } = await approvedTree(w, ['A', 'B']);
    const [a, b] = Object.values(kids);
    if (!a || !b) throw new Error('no subtasks');
    await approve(w, root);
    const at = (id: string, file: string) => join(w.home, 'worktrees', id, file);
    const build = (id: string) => {
      for (const file of ['.next/BUILD_ID', 'node_modules/p/index.js', 'dist/a.js', '.env']) {
        mkdirSync(dirname(at(id, file)), { recursive: true });
        writeFileSync(at(id, file), 'x');
      }
    };
    for (const t of [a, b]) {
      await until('its worker', () => working(w, t.id));
      writeFileSync(at(t.id, '.gitignore'), '.gitignore\n.next/\nnode_modules/\ndist/\n.env\n');
      build(t.id);
    }
    const gone = (id: string) => () => Promise.resolve(!existsSync(at(id, '.next')));
    const done = (id: string) => async () => (await node(w, id)).intent === 'done';
    release(w, a.id);
    await until('A done', done(a.id), 60_000);
    const merged = at(root.id, `${a.id}.txt`);
    await until('its work in the main task', () => Promise.resolve(existsSync(merged)));
    // Killed before it noted the merge, it keeps the build until the next one.
    await sleep(1000);
    // Whichever daemon it falls to.
    await w.daemon.kill9();
    await w.daemon.start();
    await until('its build to go', gone(a.id));
    for (const file of ['node_modules/p/index.js', 'dist/a.js', '.env']) {
      expect(existsSync(at(a.id, file)), file).toBe(true);
    }
    expect(existsSync(at(b.id, '.next'))).toBe(true);

    unlinkSync(join(dirname(w.home), 'gates', a.id));
    await setIntent(w, a.id, 'todo');
    await until('its worker again', () => working(w, a.id));
    build(a.id);
    await sleep(4000);
    expect(existsSync(at(a.id, '.next'))).toBe(true);
    for (const t of [a, b]) release(w, t.id);
    await until('all done', done(root.id), 60_000);
    for (const t of [a, b]) await until('its build to go', gone(t.id));
    expect(await cards(w)).toEqual([]);
    expect((await checkInvariants(w)).violations).toEqual([]);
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

  // Exploratory round 120 (12/24): the message was sent, but not on disk for the next daemon.
  test('what a busy agent was told while the disk was full reaches it after the restart', async () => {
    const { w, free } = await worldOnDisk(9000, 'busy-queues-input');
    const { task } = await w.capJson<{ task: { id: string } }>`task new ${'Tidy notes'}`;
    const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
    const got = (id: string) => {
      const pids = w.agentLog().filter((e) => e.t === 'start' && e['runId'] === id);
      return w
        .agentLog()
        .filter((e) => e.t === 'input' && pids.some((p) => p.pid === e.pid))
        .filter((e) => String(e['text']).includes('use tabs')).length;
    };
    await until('its worker', () => working(w, task.id));
    // A directory in its place refuses the write, as a full disk would.
    const file = join(w.home, 'runs', run.id, 'unread.json');
    mkdirSync(file);
    free(0);
    await until('a card', async () => (await cards(w)).length > 0);
    await w.capJson`run send ${run.id} --text ${'and use tabs'}`;
    await until('it in the queue', () => Promise.resolve(got(run.id) === 1));
    // Its hook has come: nothing about the message changes any more.
    await sleep(1500);
    rmdirSync(file);
    free(9000);
    let next = '';
    await until('the run that carries on', async () => {
      next = (await runs(w).catch(() => [])).find((r) => r.resumedFrom === run.id)?.id ?? '';
      return next !== '';
    });
    await until('the message', () => Promise.resolve(got(next) === 1));
  });
});
