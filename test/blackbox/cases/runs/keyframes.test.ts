// §5.3: a live run's headless screen is saved as a replay keyframe every few minutes (here every
// 300 ms), at the exact byte offset of its log, so a replay seeks from the nearest one. Checked from
// outside: `capi run keyframes / keyframe / log`, and a keyframe plus the log after it must draw
// the same screen as the whole log. Runs with CAPTAIN_BLACKBOX_REAL=1 (set in CI).
import { existsSync } from 'node:fs';
import { join } from 'node:path';
import headless from '@xterm/headless';
import type { Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';

const { Terminal } = headless;

afterEach(closeAllWorlds);

interface KeyframeInfo {
  offset: number;
  cols: number;
  rows: number;
  takenAt: string;
}
interface Chunk {
  data: string;
  nextOffset: number;
  eof: boolean;
}

async function wholeLog(w: World, id: string): Promise<Buffer> {
  const parts: Buffer[] = [];
  let offset = 0;
  for (let i = 0; i < 1000; i++) {
    const c = await w.capJson<Chunk>`run log ${id} --offset ${offset} --limit ${1048576}`;
    parts.push(Buffer.from(c.data, 'base64'));
    if (c.eof) break;
    offset = c.nextOffset;
  }
  return Buffer.concat(parts);
}

/** Visible lines and cursor of a fresh terminal fed `parts` in order. */
async function screen(cols: number, rows: number, ...parts: (string | Uint8Array)[]) {
  const t = new Terminal({ cols, rows, allowProposedApi: true });
  for (const p of parts)
    await new Promise<void>((r) => {
      t.write(p, r);
    });
  const buf = t.buffer.active;
  const lines: string[] = [];
  for (let i = 0; i < rows; i++)
    lines.push(buf.getLine(buf.viewportY + i)?.translateToString(true) ?? '');
  const out = { lines, cursor: [buf.cursorX, buf.cursorY] };
  t.dispose();
  return out;
}

describe.skipIf(!realDaemonAvailable())('runs: replay keyframes', () => {
  test('keyframes sit at exact log offsets, seek correctly and go with the task', async () => {
    const w = await world({
      agents: { worker: 'keyframes' },
      env: { CAPTAIN_KEYFRAME_EVERY_MIN: '0.005' },
    });
    const { task } = await w.capJson<{ task: Task }>`task new ${'Keyframed work'}`;
    const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
    await w.capJson`wait --any ${run.id}:idle --timeout 60s`;

    // While live: keyframes already exist.
    const live = await w.capJson<{ keyframes: KeyframeInfo[] }>`run keyframes ${run.id}`;
    expect(live.keyframes.length).toBeGreaterThan(0);

    await w.cap`run stop ${run.id} --yes`;
    await w.capJson`wait --any ${run.id}:exited,killed --timeout 30s`;

    const log = await wholeLog(w, run.id);
    const { keyframes } = await w.capJson<{ keyframes: KeyframeInfo[] }>`run keyframes ${run.id}`;
    const offsets = keyframes.map((k) => k.offset);
    expect(offsets).toEqual([...offsets].sort((a, b) => a - b));
    expect(new Set(offsets).size).toBe(offsets.length);
    // The exit keyframe covers the whole log; quiet stretches added none.
    expect(offsets.at(-1)).toBe(log.length);
    expect(keyframes.length).toBeLessThan(20);

    // One keyframe falls in the pause after phase one: its offset is exactly the end of that text.
    const between = keyframes.find((k) => {
      const before = log.subarray(0, k.offset).toString('utf8');
      return before.includes('phase-one') && !before.includes('第二阶段');
    });
    if (between === undefined) throw new Error(`no keyframe between phases: ${offsets.join(',')}`);
    const before = log.subarray(0, between.offset).toString('utf8');
    expect(before).not.toContain('\uFFFD');
    expect(before.trimEnd().endsWith('第一阶段：编译中 ✓ phase-one')).toBe(true);

    const { cols, rows } = keyframes[0] ?? { cols: 0, rows: 0 };
    const final = await screen(cols, rows, log);
    expect(final.lines.join('\n')).toContain('完成 phase-three');
    for (const k of keyframes) {
      // Asking just past a keyframe returns it; the log after it completes the screen.
      const got = await w.capJson<{
        keyframe: (KeyframeInfo & { data: string }) | null;
      }>`run keyframe ${run.id} --at ${k.offset + 1}`;
      expect(got.keyframe?.offset).toBe(k.offset);
      const kf = got.keyframe;
      if (kf === null) continue;
      expect(await screen(kf.cols, kf.rows, kf.data, log.subarray(kf.offset))).toEqual(final);
      if (kf.offset === between.offset) {
        expect(kf.data).toContain('phase-one');
        expect(kf.data).not.toContain('phase-two');
      }
    }
    const none = await w.capJson<{ keyframe: unknown }>`run keyframe ${run.id} --at ${0}`;
    expect(none.keyframe).toBeNull();

    // Deleting the task deletes the run's log and its keyframes.
    const runDir = join(w.home, 'runs', run.id);
    expect(existsSync(join(runDir, 'output.kf', 'index.jsonl'))).toBe(true);
    expect((await w.cap`task delete ${task.id} --yes`).code).toBe(0);
    expect(existsSync(runDir)).toBe(false);
  }, 90_000);
});
