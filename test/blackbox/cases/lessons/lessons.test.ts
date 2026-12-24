// Luke 12/24: what a finished task taught reaches later tasks of the same repository by itself, and
// the person drops what they do not want.
import { chmodSync, existsSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import type { Lesson, Run, Task } from '@captain/protocol';
import { afterAll, afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';

const dir = mkdtempSync(join(tmpdir(), 'lessons-'));
afterEach(closeAllWorlds);
afterAll(() => {
  rmSync(dir, { recursive: true, force: true });
});

/** A `claude` that answers with two lessons, one of them nobody said, and picks some slowly. */
function model(picks = ''): string {
  const lessons = [
    { kind: 'rule', title: 'Prices', body: 'Write A$.', evidence: 'Prices with A$' },
    { kind: 'rule', title: 'Tabs', body: 'Use tabs.', evidence: 'tabs, please' },
  ];
  const printed = { is_error: false, result: JSON.stringify({ lessons }), total_cost_usd: 0.04 };
  const file = join(dir, 'claude');
  writeFileSync(
    file,
    `#!/bin/sh\nasked=$(cat)\n${picks}\ncat <<'END'\n${JSON.stringify(printed)}\nEND\n`,
  );
  chmodSync(file, 0o755);
  return file;
}

const task = async (w: World, title: string): Promise<Task> =>
  (await w.capJson<{ task: Task }>`task new ${title} --phase approved --brief b --acceptance a`)
    .task;

const lessons = async (w: World) => (await w.capJson<{ items: Lesson[] }>`lesson list`).items;

const brief = async (w: World, id: string) =>
  (await w.capJson<{ brief: string }>`task brief ${id}`).brief;

describe.skipIf(!realDaemonAvailable())('lessons', () => {
  test('from a finished task to a later one, until the person drops it', async () => {
    const w = await world({
      env: {
        CAPTAIN_LESSONS: '1',
        CAPTAIN_LESSONS_SWEEP_S: '0.2',
        CAPTAIN_LESSONS_SETTLE_S: '0.1',
        CAPTAIN_CLAUDE_PATH: model(),
      },
    });
    const first = await task(w, 'Menu');
    await w.capJson`comment add ${first.id} --field brief --quote b --body ${'Prices with A$'}`;
    const { version } = (await w.capJson<{ task: Task }>`task show ${first.id}`).task;
    await w.capJson`task set ${first.id} --intent done --expect-version ${version}`;

    await expect.poll(() => lessons(w), { timeout: 20_000 }).toHaveLength(1);
    const [found] = await lessons(w);
    expect(found).toMatchObject({ title: 'Prices', state: 'kept', taskId: first.id });

    const later = await task(w, 'Till');
    await w.capJson`run start ${later.id}`;
    const { items: given } = await w.capJson<{
      items: Lesson[];
    }>`lesson list --given-to ${later.id}`;
    expect(given.map((l) => l.title)).toEqual(['Prices']);
    expect(await brief(w, later.id)).toContain('- **Prices** Write A$.');
    await w.capJson`lesson drop ${found?.id ?? ''}`;
    expect(await brief(w, later.id)).not.toContain('Prices');
  });

  /** A world with one lesson, whose model takes 4 s to pick; `asked` is there once it began. */
  async function picking(asked: string, env: Record<string, string> = {}): Promise<World> {
    const picks = `case "$asked" in *'about to start'*) touch ${asked}; sleep 4;; esac`;
    const w = await world({
      env: {
        CAPTAIN_LESSONS: '1',
        CAPTAIN_LESSONS_SWEEP_S: '0.2',
        CAPTAIN_LESSONS_SETTLE_S: '0.1',
        CAPTAIN_CLAUDE_PATH: model(picks),
        ...env,
      },
    });
    const first = await task(w, 'Menu');
    await w.capJson`comment add ${first.id} --field brief --quote b --body ${'Prices with A$'}`;
    const { version } = (await w.capJson<{ task: Task }>`task show ${first.id}`).task;
    await w.capJson`task set ${first.id} --intent done --expect-version ${version}`;
    await expect.poll(() => lessons(w), { timeout: 20_000 }).toHaveLength(1);
    return w;
  }

  // The model takes seconds. An agent on a task cancelled meanwhile did it and handed it over, and
  // the task was open again (exploratory TQ97, 12/24).
  test('a task cancelled while they are picked gets no agent', async () => {
    const asked = join(dir, 'asked');
    const w = await picking(asked);
    const later = await task(w, 'Till');
    const start = w.cap`run start ${later.id} --json`;
    await expect.poll(() => existsSync(asked), { timeout: 10_000 }).toBe(true);
    await w.capJson`task set ${later.id} --intent cancelled --expect-version ${later.version}`;
    expect((await start).stdout).toContain('was cancelled or paused meanwhile');
    const runs = await w.capJson<{ items: unknown[] }>`run list --task-id ${later.id}`;
    expect(runs.items).toEqual([]);
  });

  // The same for the leader the daemon starts itself: it worked on in the paused tree (exploratory
  // HS160, 12/24).
  test('a tree paused while they are picked gets no leader', async () => {
    const asked = join(dir, 'asked-for-leader');
    const w = await picking(asked, { CAPTAIN_SCHEDULER: '1' });
    const { task: root } = await w.capJson<{ task: Task }>`task new ${'Till'} --phase draft`;
    await w.capJson`task new ${'Till part'} --parent ${root.id} --brief b --acceptance a`;
    await w.capJson`plan approve ${root.id} --expect-version 0`;
    await expect.poll(() => existsSync(asked), { timeout: 10_000 }).toBe(true);
    const { version } = (await w.capJson<{ task: Task }>`task show ${root.id}`).task;
    await w.capJson`task set ${root.id} --intent blocked --expect-version ${version}`;
    // Past the model's answer and the start that came after it.
    await new Promise((r) => setTimeout(r, 7000));
    const { items } = await w.capJson<{ items: Run[] }>`run list --limit 100`;
    expect(items.filter((r) => r.role === 'leader')).toEqual([]);
  });
});
