import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { newId, type RunId } from '@captain/protocol';
import type { CleanupJob } from '@captain/core';
import type { LaunchPlan } from '@captain/adapters';
import { afterEach, describe, expect, test, vi } from 'vitest';
import { bytesOf, purge } from '../src/domains/runs/cleanup.ts';
import {
  KEYFRAME_INDEX,
  KeyframeRecorder,
  keyframeDirOf,
  listKeyframes,
  readKeyframe,
  writeKeyframe,
} from '../src/domains/runs/keyframes.ts';
import { Screen, VtTracker } from '../src/domains/runs/screen.ts';
import { Supervisor, type ExitInfo } from '../src/domains/runs/supervisor.ts';
import { quietLog, until } from './helpers.ts';

const dirs: string[] = [];
afterEach(() => {
  for (const d of dirs.splice(0)) rmSync(d, { recursive: true, force: true });
});
function tmp(): string {
  const d = mkdtempSync('/tmp/cpt-kf-');
  dirs.push(d);
  return d;
}

/** What a fresh terminal shows after `screen` then `tail`: the replay a client does. */
async function render(cols: number, rows: number, screen: string, tail: string) {
  const s = new Screen(cols, rows);
  s.write(screen);
  s.write(tail);
  await s.flush();
  const out = { probe: s.probe(), text: s.text(200) };
  s.dispose();
  return out;
}

// Wide CJK, colours, cursor moves, a clear and enough lines to scroll.
const CHUNKS = [
  '\x1b[1;32m构建\x1b[0m 开始\r\n',
  '第一步：编译 ✓\r\n',
  '\x1b[2J\x1b[H',
  ...Array.from({ length: 30 }, (_, i) => `行 ${i} ── 中文输出 ${'字'.repeat(i % 7)}\r\n`),
  '\x1b[5;3H覆盖\x1b[K',
  '\x1b[38;5;196m红',
  '色\x1b[0m 结束\r\n',
];

describe('Screen keyframes: log byte offsets', () => {
  test('the offset is the UTF-8 length of what was parsed, not UTF-16 units', async () => {
    const s = new Screen(40, 8);
    s.write('你好');
    await s.flush();
    expect(s.keyframe()?.offset).toBe(6);
    s.write('a\u{1F600}b');
    await s.flush();
    expect(s.keyframe()?.offset).toBe(6 + 1 + 4 + 1);
    expect(s.parsedOffset).toBe(12);
    s.dispose();
  });

  test('a base offset counts what an earlier process left in the log', async () => {
    const s = new Screen(40, 8, 100, 1000);
    expect(s.keyframe()?.offset).toBe(1000);
    s.write('中');
    await s.flush();
    expect(s.keyframe()?.offset).toBe(1003);
    s.dispose();
  });

  test('no keyframe while a chunk ends inside an escape sequence', async () => {
    const s = new Screen(40, 8);
    s.write('ab\x1b[3');
    await s.flush();
    expect(s.keyframe()).toBeNull();
    s.write('1m红');
    await s.flush();
    expect(s.keyframe()?.offset).toBe(Buffer.byteLength('ab\x1b[31m红'));
    s.write('\x1b]0;title');
    await s.flush();
    expect(s.keyframe()).toBeNull();
    s.write('\x07');
    await s.flush();
    expect(s.keyframe()).not.toBeNull();
    s.dispose();
  });

  test('keyframe plus the log after it renders what the whole log renders', async () => {
    const live = new Screen(50, 12, 100);
    const log: Buffer[] = [];
    const shots = [];
    for (const [i, c] of CHUNKS.entries()) {
      live.write(c);
      log.push(Buffer.from(c, 'utf8'));
      if (i % 5 === 2) {
        await live.flush();
        const k = live.keyframe();
        if (k !== null) shots.push(k);
      }
    }
    await live.flush();
    const whole = Buffer.concat(log);
    const want = { probe: live.probe(), text: live.text(200) };
    expect(want.text).toContain('红色 结束');
    expect(shots.length).toBeGreaterThan(3);
    for (const k of shots) {
      // Every keyframe sits on a chunk boundary, so the tail decodes cleanly.
      const tail = whole.subarray(k.offset).toString('utf8');
      expect(Buffer.byteLength(tail)).toBe(whole.length - k.offset);
      expect(await render(k.cols, k.rows, k.data, tail)).toEqual(want);
    }
    // And the replay of the log from 0 agrees: the offsets mean bytes of this log.
    expect(await render(50, 12, '', whole.toString('utf8'))).toEqual(want);
    live.dispose();
  });
});

describe('VtTracker', () => {
  test.each([
    ['plain', 'abc', true],
    ['csi open', '\x1b[1;', false],
    ['csi closed', '\x1b[1;2H', true],
    ['esc intermediate', '\x1b(', false],
    ['esc charset', '\x1b(B', true],
    ['osc open', '\x1b]8;;http://x', false],
    ['osc by ST', '\x1b]0;t\x1b\\', true],
    ['dcs open', '\x1bP1$r', false],
    ['8-bit csi', '\x9b1', false],
    ['8-bit osc', '\x9d0;t', false],
    ['8-bit st', '\x9d0;t\x9c', true],
    ['cancelled', '\x1b[1\x18', true],
    ['lone esc', '\x1b', false],
  ])('%s', (_name, data, ground) => {
    expect(new VtTracker().feed(data)).toBe(ground);
  });
});

describe('keyframe store', () => {
  test('nearest at or before an offset; a torn or foreign index line is skipped', async () => {
    const dir = join(tmp(), 'output.kf');
    expect(await listKeyframes(dir)).toEqual([]);
    expect(await readKeyframe(dir, 100)).toBeNull();
    await writeKeyframe(
      dir,
      { data: 'A', offset: 10, cols: 80, rows: 24 },
      '2026-12-17T00:00:00.000Z',
    );
    await writeKeyframe(
      dir,
      { data: 'B', offset: 50, cols: 100, rows: 30 },
      '2026-12-17T00:05:00.000Z',
    );
    writeFileSync(
      join(dir, KEYFRAME_INDEX),
      `${readFileSync(join(dir, KEYFRAME_INDEX), 'utf8')}{"off`,
    );
    writeFileSync(
      join(dir, KEYFRAME_INDEX),
      `junk\n${readFileSync(join(dir, KEYFRAME_INDEX), 'utf8')}`,
    );
    expect((await listKeyframes(dir)).map((k) => k.offset)).toEqual([10, 50]);
    expect(await readKeyframe(dir, 9)).toBeNull();
    expect(await readKeyframe(dir, 10)).toMatchObject({ offset: 10, data: 'A', cols: 80 });
    expect(await readKeyframe(dir, 49)).toMatchObject({ offset: 10, data: 'A' });
    expect(await readKeyframe(dir, 1e9)).toMatchObject({
      offset: 50,
      data: 'B',
      cols: 100,
      rows: 30,
      takenAt: '2026-12-17T00:05:00.000Z',
    });
    rmSync(join(dir, '000000000050.ans'));
    expect(await readKeyframe(dir, 60)).toBeNull();
  });

  test('keyframeDirOf sits next to the log', () => {
    expect(keyframeDirOf('/h/runs/r_1/output.log')).toBe('/h/runs/r_1/output.kf');
    expect(keyframeDirOf('/x/raw')).toBe('/x/raw.kf');
  });

  test('the recorder writes only when output arrived, and a failure only logs', async () => {
    const dir = join(tmp(), 'output.kf');
    let shot: { data: string; offset: number; cols: number; rows: number } | null = null;
    const rec = new KeyframeRecorder({
      dir,
      everyMs: 0,
      take: () => shot,
      log: quietLog,
      since: 5,
    });
    rec.start(); // everyMs 0: no timer
    await rec.tick();
    shot = { data: 'x', offset: 5, cols: 10, rows: 5 };
    await rec.tick();
    expect(await listKeyframes(dir)).toEqual([]);
    shot = { data: 'y', offset: 9, cols: 10, rows: 5 };
    await rec.tick();
    await rec.tick();
    expect((await listKeyframes(dir)).map((k) => k.offset)).toEqual([9]);
    shot = { data: 'z', offset: 12, cols: 10, rows: 5 };
    await rec.stop(true);
    expect((await listKeyframes(dir)).map((k) => k.offset)).toEqual([9, 12]);

    const blocked = join(tmp(), 'file');
    writeFileSync(blocked, '');
    const warn = vi.fn();
    const log = { ...quietLog, warn };
    const bad = new KeyframeRecorder({
      dir: join(blocked, 'output.kf'),
      everyMs: 0,
      take: () => ({ data: 'q', offset: 1, cols: 1, rows: 1 }),
      log,
    });
    await bad.tick();
    expect(warn).toHaveBeenCalledWith('keyframe write failed', expect.anything());
    const throwing = new KeyframeRecorder({
      dir,
      everyMs: 0,
      take: () => {
        throw new Error('boom');
      },
      log,
    });
    await throwing.tick();
    expect(warn).toHaveBeenCalledWith('keyframe serialize failed', expect.anything());
  });

  test('the recorder timer takes keyframes on its own', async () => {
    const dir = join(tmp(), 'output.kf');
    let offset = 0;
    const rec = new KeyframeRecorder({
      dir,
      everyMs: 20,
      take: () => ({ data: 's', offset: ++offset, cols: 2, rows: 2 }),
      log: quietLog,
    });
    rec.start();
    rec.start();
    await until(async () => (await listKeyframes(dir)).length >= 2 || undefined, 3000, 'kfs');
    await rec.stop(false);
  });
});

describe('cleanup removes keyframes with their log', () => {
  test('a log in its own run dir takes the dir; a shared-dir log takes its .kf too', async () => {
    const runsDir = tmp();
    const own = join(runsDir, 'r_1', 'output.log');
    const nested = join(runsDir, 'old', 'r_2.log');
    for (const p of [own, nested]) {
      mkdirSync(join(p, '..'), { recursive: true });
      writeFileSync(p, 'log');
      await writeKeyframe(keyframeDirOf(p), { data: 'kf!', offset: 3, cols: 1, rows: 1 }, 't');
    }
    expect(await bytesOf([nested], runsDir)).toBeGreaterThan(3 + 3);
    const job = {
      id: 'cj_1',
      items: [own, nested].map((target) => ({ kind: 'file', target, done: false })),
    } as unknown as CleanupJob;
    const results = await purge(job, runsDir);
    expect(results.every((r) => r.error === undefined)).toBe(true);
    expect(await listKeyframes(keyframeDirOf(own))).toEqual([]);
    expect(await listKeyframes(keyframeDirOf(nested))).toEqual([]);
    expect(() => readFileSync(nested)).toThrow();
  });
});

describe('Supervisor keyframes', () => {
  function supervisor(runsDir: string, exits: Map<RunId, ExitInfo>) {
    return new Supervisor({
      runsDir,
      log: quietLog,
      trust: () => Promise.resolve('trusted'),
      graceMs: 300,
      procRefreshMs: 60_000,
      keyframeEveryMs: 100,
      initialSize: { cols: 60, rows: 10 },
      hooks: {
        streamLine: () => undefined,
        screenChanged: () => undefined,
        exited: (id, info) => exits.set(id, info),
      },
    });
  }
  function plan(script: string): LaunchPlan {
    return {
      kind: 'pty',
      file: '/bin/sh',
      args: ['-c', script],
      env: {
        PATH: process.env['PATH'] ?? '/usr/bin:/bin',
        TERM: 'xterm-256color',
        LANG: 'C.UTF-8',
      },
      cwd: '/tmp',
      sessionRef: crypto.randomUUID(),
      setupFiles: [],
      preconditions: [],
    };
  }

  test('a live run keeps keyframes at exact log offsets, also after its log is appended to', async () => {
    const runsDir = tmp();
    const exits = new Map<RunId, ExitInfo>();
    const sup = supervisor(runsDir, exits);
    const id = newId('run') as RunId;
    const logPath = join(sup.runDir(id), 'output.log');
    const kfDir = keyframeDirOf(logPath);
    const script =
      "printf '第一阶段 输出\\r\\n'; sleep 0.4; printf '\\033[31m第二阶段\\033[0m\\r\\n'; sleep 0.4; printf '完'";
    const started = await sup.start(id, plan(script));
    expect(started.ok).toBe(true);
    await until(() => exits.get(id), 10_000, 'exit');
    const log1 = readFileSync(logPath);
    const first = await listKeyframes(kfDir);
    expect(first.length).toBeGreaterThanOrEqual(2);
    // The exit keyframe covers the whole log.
    expect(first.at(-1)?.offset).toBe(log1.length);
    const final = await render(60, 10, '', log1.toString('utf8'));
    for (const k of first) {
      const kf = await readKeyframe(kfDir, k.offset);
      if (kf === null) throw new Error('keyframe missing');
      expect(kf.offset).toBe(k.offset);
      expect(log1.subarray(0, k.offset).toString('utf8')).not.toContain('\uFFFD');
      const tail = log1.subarray(k.offset).toString('utf8');
      expect(await render(kf.cols, kf.rows, kf.data, tail)).toEqual(final);
    }

    // Same run id again (a log opened for append): offsets continue from the old size.
    exits.clear();
    expect((await sup.start(id, plan("printf 'again 再来'; sleep 0.3"))).ok).toBe(true);
    await until(() => exits.get(id), 10_000, 'second exit');
    const log2 = readFileSync(logPath);
    const second = (await listKeyframes(kfDir)).filter((k) => k.offset > log1.length);
    expect(second.at(-1)?.offset).toBe(log2.length);
    const last = await readKeyframe(kfDir, log2.length);
    expect(last?.data).toContain('again 再来');
    expect(last?.data).not.toContain('第一阶段');
  }, 20_000);

  test('keyframes off: nothing written', async () => {
    const runsDir = tmp();
    const exits = new Map<RunId, ExitInfo>();
    const sup = new Supervisor({
      runsDir,
      log: quietLog,
      trust: () => Promise.resolve('trusted'),
      keyframeEveryMs: 0,
      hooks: {
        streamLine: () => undefined,
        screenChanged: () => undefined,
        exited: (rid, info) => exits.set(rid, info),
      },
    });
    const id = newId('run') as RunId;
    await sup.start(id, plan("printf 'x'"));
    await until(() => exits.get(id), 10_000, 'exit');
    expect(await listKeyframes(keyframeDirOf(join(sup.runDir(id), 'output.log')))).toEqual([]);
  }, 15_000);
});
