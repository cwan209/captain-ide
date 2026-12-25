// Luke 12/25: Quoll reads its own reports and finds what could go better, what calls the person
// back first. The facts are counted by the daemon; one question to a model picks from them.
import { chmodSync, existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import type { Ask, Improvements, Task } from '@captain/protocol';
import { afterAll, afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, realDaemonAvailable, world } from '../../harness.ts';

const dir = mkdtempSync(join(tmpdir(), 'improve-'));
afterEach(closeAllWorlds);
afterAll(() => {
  rmSync(dir, { recursive: true, force: true });
});

interface Answer {
  improvements: Improvements | null;
}

describe.skipIf(!realDaemonAvailable())('task improve', () => {
  test('names what called the person back, and keeps the answer', async () => {
    const point = {
      facts: ['C1'],
      share: 1,
      title: 'Settle the name in the plan',
      problem: 'You were asked for a file name.',
      change: 'Ask in the plan.',
      before: ['Work', 'Ask you'],
      after: ['Work'],
    };
    const printed = {
      is_error: false,
      result: JSON.stringify({ points: [point, { ...point, facts: ['C99'] }] }),
      total_cost_usd: 0.04,
    };
    const claude = join(dir, 'claude');
    const prompt = join(dir, 'prompt.txt');
    writeFileSync(
      claude,
      `#!/bin/sh\ncat > ${prompt}\ncat <<'END'\n${JSON.stringify(printed)}\nEND\n`,
    );
    chmodSync(claude, 0o755);
    const w = await world({
      env: { CAPTAIN_LESSONS: '0', CAPTAIN_CLAUDE_PATH: claude },
      agents: { worker: 'asks-and-stops' },
    });
    const { task } = await w.capJson<{
      task: Task;
    }>`task new Menu --phase approved --brief b --acceptance a`;
    await w.capJson`run start ${task.id}`;
    const asks = async () => (await w.capJson<{ items: Ask[] }>`ask list`).items;
    await expect.poll(asks, { timeout: 20_000 }).toHaveLength(1);

    const none = await w.capJson<Answer>`task improve ${task.id} --saved`;
    expect(none.improvements).toBeNull();
    expect(existsSync(prompt)).toBe(false);

    const { improvements: got } = await w.capJson<Answer>`task improve ${task.id}`;
    expect(readFileSync(prompt, 'utf8')).toContain('Which file name?');
    expect(got?.calledBack.times).toBe(1);
    // The second point stands on a fact that is not there.
    expect(got?.points).toHaveLength(1);
    expect(got?.points[0]).toMatchObject({ saves: 'attention', title: point.title, share: 1 });
    expect(got?.points[0]?.now.calledBack).toBe(1);
    const again = await w.capJson<Answer>`task improve ${task.id} --saved`;
    expect(again.improvements).toEqual(got);
  });
});
