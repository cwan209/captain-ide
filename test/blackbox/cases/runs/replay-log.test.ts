// #27: a finished run replays from its log. `run log` hands out the raw bytes in ranges.
// Runs with CAPTAIN_BLACKBOX_REAL=1 (set in CI).
import type { Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, realDaemonAvailable, world } from '../../harness.ts';

afterEach(closeAllWorlds);

interface Chunk {
  data: string;
  offset: number;
  nextOffset: number;
  size: number;
  eof: boolean;
}

describe.skipIf(!realDaemonAvailable())('runs: replay log', () => {
  test('the log of a finished run reads back in ranges, whole', async () => {
    const w = await world({ agents: { worker: 'complete-task' } });
    const { task } = await w.capJson<{ task: Task }>`task new ${'Add login page'}`;
    const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
    await w.capJson`wait --any ${run.id}:idle --timeout 60s`;
    await w.cap`run stop ${run.id} --yes`;
    await w.capJson`wait --any ${run.id}:exited,killed --timeout 30s`;

    const parts: Buffer[] = [];
    let offset = 0;
    for (let i = 0; i < 1000; i++) {
      const c = await w.capJson<Chunk>`run log ${run.id} --offset ${offset} --limit ${64}`;
      expect(c.offset).toBe(offset);
      parts.push(Buffer.from(c.data, 'base64'));
      if (c.eof) break;
      offset = c.nextOffset;
    }
    const text = Buffer.concat(parts).toString('utf8');
    expect(text).toContain('Working on task');
    expect(text).toContain('Done: evidence logged');
    const whole = await w.capJson<Chunk>`run log ${run.id}`;
    expect(Buffer.from(whole.data, 'base64').toString('utf8')).toBe(text);
    // Past the end is empty, not an error.
    const past = await w.capJson<Chunk>`run log ${run.id} --offset ${whole.size + 10}`;
    expect(past).toMatchObject({ data: '', eof: true });
  });
});
