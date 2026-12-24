// Luke 12/24: what a finished task taught reaches later tasks of the same repository by itself, and
// the person drops what they do not want.
import { chmodSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import type { Lesson, Task } from '@captain/protocol';
import { afterAll, afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';

const dir = mkdtempSync(join(tmpdir(), 'lessons-'));
afterEach(closeAllWorlds);
afterAll(() => {
  rmSync(dir, { recursive: true, force: true });
});

/** A `claude` that answers its one question with two lessons, one of them nobody said. */
function model(): string {
  const lessons = [
    { kind: 'rule', title: 'Prices', body: 'Write A$.', evidence: 'Prices with A$' },
    { kind: 'rule', title: 'Tabs', body: 'Use tabs.', evidence: 'tabs, please' },
  ];
  const printed = { is_error: false, result: JSON.stringify({ lessons }), total_cost_usd: 0.04 };
  const file = join(dir, 'claude');
  writeFileSync(file, `#!/bin/sh\ncat >/dev/null\ncat <<'END'\n${JSON.stringify(printed)}\nEND\n`);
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
});
