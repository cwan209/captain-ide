import { existsSync, mkdtempSync, rmSync } from 'node:fs';
import { join } from 'node:path';
import { newId, type RunId } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { collectTree, parsePs, type ProcRow } from '../src/domains/runs/procTree.ts';
import { Screen } from '../src/domains/runs/screen.ts';
import { Supervisor, listProcesses, type ExitInfo } from '../src/domains/runs/supervisor.ts';
import { createLogger, type Logger } from '../src/log.ts';
import { quietLog, until } from './helpers.ts';
import type { LaunchPlan } from '@captain/adapters';

const dirs: string[] = [];
afterEach(() => {
  for (const d of dirs.splice(0)) rmSync(d, { recursive: true, force: true });
});

function supervisor(
  exits: Map<RunId, ExitInfo>,
  over: { procRefreshMs?: number; log?: Logger } = {},
) {
  const runsDir = mkdtempSync('/tmp/cpt-runs-');
  dirs.push(runsDir);
  return new Supervisor({
    runsDir,
    log: over.log ?? quietLog,
    trust: () => Promise.resolve('trusted'),
    graceMs: 300,
    // Far beyond the test's length: the tree test must not depend on the timer's record.
    procRefreshMs: over.procRefreshMs ?? 60_000,
    hooks: {
      streamLine: () => undefined,
      screenChanged: () => undefined,
      exited: (id, info) => exits.set(id, info),
    },
  });
}

function shPlan(script: string, over: Partial<LaunchPlan> = {}): LaunchPlan {
  return {
    kind: 'pty',
    file: '/bin/sh',
    args: ['-c', script],
    env: { PATH: process.env['PATH'] ?? '/usr/bin:/bin', TERM: 'xterm-256color' },
    cwd: '/tmp',
    sessionRef: crypto.randomUUID(),
    setupFiles: [],
    preconditions: [],
    ...over,
  };
}

const isAlive = async (pid: number) => (await listProcesses()).some((p) => p.pid === pid);

describe('Supervisor', () => {
  test('stop reaps the whole tree, including a child that left the process group', async () => {
    const exits = new Map<RunId, ExitInfo>();
    const sup = supervisor(exits);
    const id = newId('run') as RunId;
    const started = await sup.start(
      id,
      shPlan(
        // The pause lets the record taken at start miss the children, as a later fork would.
        "sleep 0.5; sleep 300 & perl -MPOSIX -e 'POSIX::setsid(); exec @ARGV' sleep 301 & echo ready; wait",
      ),
    );
    expect(started.ok).toBe(true);
    if (!started.ok) return;
    // Wait until both sleeps exist. No wait for the timer's record: stop() must take its own.
    const kids = await until<ProcRow[]>(
      async () => {
        const tree = collectTree(await listProcesses(), started.pid, started.pid);
        return tree.length >= 3 ? tree : undefined;
      },
      5000,
      'children',
    );
    const info = await sup.stop(id);
    expect(info?.stoppedByUs).toBe(true);
    expect(exits.get(id)?.stoppedByUs).toBe(true);
    for (const k of kids)
      await until(async () => !(await isAlive(k.pid)), 3000, `pid ${k.pid} gone`);
    expect(sup.active()).toEqual([]);
  }, 15_000);

  test('proc.json: overlapping refreshes never collide, and none writes it back after exit (#182)', async () => {
    const warnings: string[] = [];
    const log = createLogger({ level: 'warn', write: (l) => warnings.push(l) });
    const exits = new Map<RunId, ExitInfo>();
    // A 1 ms timer keeps refreshes overlapping (ps takes longer than that), as the timer and a stop did.
    const sup = supervisor(exits, { procRefreshMs: 1, log });
    const id = newId('run') as RunId;
    const started = await sup.start(id, shPlan('sleep 0.6'));
    expect(started.ok).toBe(true);
    await until(() => (exits.has(id) ? true : undefined), 5000, 'exit');
    // Let any refresh still in flight finish: it must not bring the file back.
    await new Promise((r) => setTimeout(r, 300));
    expect(warnings.filter((w) => w.includes('proc record'))).toEqual([]);
    expect(existsSync(join(sup.runDir(id), 'proc.json'))).toBe(false);
  });

  test('one live process per session', async () => {
    const sup = supervisor(new Map());
    const plan = shPlan('sleep 30');
    const a = newId('run') as RunId;
    await sup.start(a, plan);
    await expect(sup.start(newId('run') as RunId, plan)).rejects.toThrow(/one process per session/);
    await sup.stop(a, { force: true });
  });

  test('pty bytes only at an empty prompt; untrusted directory never spawns', async () => {
    const sup = supervisor(new Map());
    const id = newId('run') as RunId;
    await sup.start(id, shPlan("printf 'Do you trust this folder?'; sleep 30"));
    await until(() => sup.probe(id)?.lines[0]?.includes('trust'), 3000, 'dialog');
    expect(
      await sup.deliver(id, { via: 'pty', bytes: '\r', requireInputPrompt: true }, () => false),
    ).toBe('not_at_prompt');
    await sup.stop(id, { force: true });

    const blocked = new Supervisor({
      runsDir: '/tmp',
      log: quietLog,
      trust: () => Promise.resolve('untrusted'),
      hooks: {
        streamLine: () => undefined,
        screenChanged: () => undefined,
        exited: () => undefined,
      },
    });
    const r = await blocked.start(
      newId('run') as RunId,
      shPlan('true', { preconditions: [{ kind: 'workspace_trust', path: '/x' }] }),
    );
    expect(r).toEqual({ ok: false, reason: 'workspace_trust', path: '/x' });

    // A directory Captain owns: the grant is recorded, then the run starts.
    let trusted = false;
    const granting = new Supervisor({
      runsDir: mkdtempSync('/tmp/cpt-runs-'),
      log: quietLog,
      trust: () => Promise.resolve(trusted ? 'trusted' : 'untrusted'),
      grantTrust: (dir) => {
        trusted = dir === '/captain/worktrees/w1';
        return Promise.resolve(trusted);
      },
      hooks: {
        streamLine: () => undefined,
        screenChanged: () => undefined,
        exited: () => undefined,
      },
    });
    const ok = await granting.start(
      newId('run') as RunId,
      shPlan('true', {
        preconditions: [{ kind: 'workspace_trust', path: '/captain/worktrees/w1' }],
      }),
    );
    expect(ok).toMatchObject({ ok: true });
  });

  test('headless: stdin lines in, stream lines out, closing stdin ends it normally', async () => {
    const lines: unknown[] = [];
    const exits = new Map<RunId, ExitInfo>();
    const runsDir = mkdtempSync('/tmp/cpt-runs-');
    dirs.push(runsDir);
    const sup = new Supervisor({
      runsDir,
      log: quietLog,
      trust: () => Promise.resolve('trusted'),
      graceMs: 2000,
      hooks: {
        streamLine: (_id, d) => lines.push(d),
        screenChanged: () => undefined,
        exited: (id, i) => exits.set(id, i),
      },
    });
    const id = newId('run') as RunId;
    // Echo each stdin line back as {"type":"echo",...}; exit 1 on EOF like claude -p (spike §3).
    const script =
      'while IFS= read -r l; do printf \'{"type":"echo","got":%s}\\n\' "$l"; done; exit 1';
    await sup.start(id, { ...shPlan(script), kind: 'headless', stdinLines: [{ n: 1 }] });
    expect(await sup.deliver(id, { via: 'stdin', line: { n: 2 } }, () => false)).toBe('delivered');
    await until(() => lines.length === 2, 3000, 'two lines');
    expect(lines).toEqual([
      { type: 'echo', got: { n: 1 } },
      { type: 'echo', got: { n: 2 } },
    ]);
    const info = await sup.stop(id);
    expect(info).toMatchObject({ exitCode: 1, stoppedByUs: true });
  });
  test('the pty takes the smallest attached client; a client leaving gives the room back', async () => {
    const sup = supervisor(new Map());
    const id = newId('run') as RunId;
    // Prints the pty's size whenever asked, so the test reads what the agent would see.
    const started = await sup.start(id, shPlan('while read _; do stty size; done'));
    expect(started.ok).toBe(true);
    if (!started.ok) return;
    const sink = () => ({ output: () => undefined, ended: () => undefined });
    const wide = sink();
    const narrow = sink();
    const a = sup.attach(id, wide);
    const b = sup.attach(id, narrow);
    if (a === null || b === null) throw new Error('no terminal');
    sup.resize(id, 200, 50, wide);
    sup.resize(id, 90, 60, narrow);
    sup.setTakenOver(id, true);
    const size = async (): Promise<string> => {
      sup.input(id, '\n');
      await new Promise((r) => setTimeout(r, 150));
      const lines = sup.probe(id)?.lines.filter((l) => /^\d+ \d+$/.test(l.trim()));
      return lines?.at(-1)?.trim() ?? '';
    };
    expect(
      await until(async () => ((await size()) === '50 90' ? 'ok' : undefined), 3000, 'min size'),
    ).toBe('ok');
    b.detach();
    expect(
      await until(async () => ((await size()) === '50 200' ? 'ok' : undefined), 3000, 'room back'),
    ).toBe('ok');
    await sup.stop(id);
  }, 15_000);
});

describe('Screen', () => {
  test('a probe taken as output arrives misses it; after flush it is there (#179)', async () => {
    const s = new Screen(60, 6);
    s.write('Do you trust the files in this folder?\r\n❯ 1. No, exit\r\n');
    // What the starting probe used to read when a timer fired right after the dialog arrived.
    expect(s.probe().lines.join('\n')).not.toContain('Do you trust');
    await s.flush();
    expect(s.probe().lines.join('\n')).toContain('Do you trust');
    s.dispose();
  });

  test('snapshot + pending reproduce the screen while parsing is in flight', async () => {
    const s = new Screen(40, 6);
    s.write('line one\r\n\u001b[1mbold\u001b[0m\r\n');
    const { snapshot, pending } = s.snapshot();
    s.write('after\r\n');
    await s.flush();
    const { Terminal } = (await import('@xterm/headless')).default;
    const t = new Terminal({ cols: snapshot.cols, rows: snapshot.rows, allowProposedApi: true });
    await new Promise<void>((r) => {
      t.write(snapshot.data + pending + 'after\r\n', r);
    });
    expect(s.text(10)).toBe('line one\nbold\nafter');
    const shown = [0, 1, 2].map((i) => t.buffer.active.getLine(i)?.translateToString(true));
    expect(shown).toEqual(['line one', 'bold', 'after']);
    t.dispose();
    s.dispose();
  });
});

describe('procTree', () => {
  test('parsePs and collectTree follow ppid and group', () => {
    const rows = parsePs(
      [
        '  10     1    10 Mon Dec 14 21:56:56 2026',
        '  11    10    10 Mon Dec 14 21:56:57 2026',
        '  12    11    12 Mon Dec 14 21:56:58 2026',
        '  13     1    10 Mon Dec 14 21:56:59 2026',
        '  14     1    14 Mon Dec 14 21:57:00 2026',
        'garbage',
      ].join('\n'),
    );
    expect(rows).toHaveLength(5);
    expect(rows[0]).toEqual({ pid: 10, ppid: 1, pgid: 10, start: 'Mon Dec 14 21:56:56 2026' });
    expect(
      collectTree(rows, 10, 10)
        .map((r) => r.pid)
        .sort(),
    ).toEqual([10, 11, 12, 13]);
  });
});
