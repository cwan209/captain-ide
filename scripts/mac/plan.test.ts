import { readFileSync } from 'node:fs';
import { describe, expect, it } from 'vitest';
import {
  BUILD_BYTES,
  buildOf,
  cargoSteps,
  cleanEnv,
  DESKTOP_FIRST,
  diskProblem,
  driverProblems,
  gateAction,
  allPassed,
  hangingTests,
  inTwoHalves,
  retryOf,
  keepBuild,
  macCheckPassed,
  NoRoom,
  processTree,
  pullHead,
  Refused,
  scopeOf,
  stepProblem,
  stopped,
} from './plan.ts';

const opts = { jobs: 4, screens: '/r/screens', bless: false };
const names = (answer: string) => cargoSteps(scopeOf(answer), opts).map((s) => s.name);

describe('Mac mini check', () => {
  it('runs what the commit can affect, and refuses an answer it cannot read', () => {
    expect(names('-p captain-desktop')).toEqual([
      'desktop-clippy',
      'desktop-test',
      'demo-build',
      'demo-driver',
    ]);
    expect(names('-p captain-cli -p captain-mux')).toEqual(['clippy', 'test']);
    expect(names('all')).toHaveLength(6);
    expect(() => scopeOf('')).toThrow();
    expect(() => scopeOf('-p captain-cli; rm x')).toThrow();
  });

  it('blesses only the screenshot harnesses', () => {
    const steps = cargoSteps(scopeOf('all'), { ...opts, bless: true });
    expect(steps.map((s) => s.name)).toEqual(['bless']);
    expect(steps[0]?.env).toMatchObject({ CAPTAIN_DESKTOP_BLESS: '1' });
  });

  it('never takes a fork', () => {
    const ours = ['me/x', 'me/renamed'];
    const pr = (full_name: string) => ({ head: { sha: 'abc', repo: { full_name } } });
    expect(pullHead(pr('me/x'), ours)).toBe('abc');
    expect(pullHead(pr('me/renamed'), ours)).toBe('abc');
    expect(() => pullHead(pr('you/x'), ours)).toThrow(/fork/);
    expect(() => pullHead({ head: { sha: 'abc', repo: null } }, ours)).toThrow(/fork/);
  });

  it('drops what ties the caller to a repo or a Captain home', () => {
    const env = { PATH: '/bin', GIT_DIR: '/r/.git', CAPTAIN_HOME: '/h', CARGO_TARGET_DIR: '/t' };
    expect(cleanEnv(env)).toEqual({ PATH: '/bin' });
  });

  it('reads the driver replies', () => {
    const script = 'click id:go\nfind label:"已批准，马上开始"\nfind label:"模型 → sonnet"\nquit\n';
    const found = '{"ok":true,"label":"已批准，马上开始"}\n{"ok":true,"label":"模型 → sonnet"}';
    expect(driverProblems(found, script)).toEqual([]);
    expect(driverProblems('{"ok":true,"label":"模型 → sonnet"}\n{"ok":false}', script)).toEqual([
      'missing reply: 已批准，马上开始',
      'a driver step failed',
    ]);
    expect(driverProblems(found, 'quit\n')).toHaveLength(1);
    const demo = readFileSync('rust/crates/captain-desktop/tests/e2e/demo.driver', 'utf8');
    expect(driverProblems('', demo).length).toBeGreaterThanOrEqual(4);
  });

  it('runs a few failed tests once more by themselves, and nothing else', () => {
    const step = { name: 'test', cmd: ['cargo', 'test', '-p', 'x'], env: {} };
    const failed = (...names: string[]) => names.map((n) => `\ntest ${n} ... FAILED`).join('');
    const only = ['--', '--exact', '--test-threads=1', 'a::b'];
    expect(retryOf(step, failed('a::b', 'a::b'))?.cmd).toEqual([...step.cmd, ...only]);
    expect(retryOf(step, 'error: could not compile')).toBeUndefined();
    expect(retryOf(step, failed('a', 'b', 'c', 'd'))).toBeUndefined();
    const hang = '\ntest z has been running for over 60 seconds\n';
    expect(retryOf(step, failed('a') + hang)).toBeUndefined();
    expect(retryOf({ ...step, cmd: ['cargo', 'clippy'] }, failed('a'))).toBeUndefined();
    expect(allPassed(['a::b'], '\ntest a::b ... ok\n')).toBe(true);
    expect(allPassed(['a::b'], '\nrunning 0 tests\n')).toBe(false);
  });

  it('names the test that hangs, and finds what a step started', () => {
    const slow = (name: string) => `test ${name} has been running for over 60 seconds\n`;
    expect(hangingTests(`${slow('a::stuck')}${slow('b::slow')}test b::slow ... ok\n`)).toEqual([
      'a::stuck',
    ]);
    expect(processTree('  10 1\n  11 10\n  12 11\n  13 1\n 100 12\n', 10)).toEqual([
      10, 11, 12, 100,
    ]);
  });

  it('lets a release through on the full check only', () => {
    const with_ = (context: string, state: string) => ({ statuses: [{ context, state }] });
    expect(macCheckPassed(with_('mac-mini-full', 'success'))).toBe(true);
    expect(macCheckPassed(with_('mac-mini', 'success'))).toBe(false);
    expect(macCheckPassed(with_('mac-mini-full', 'pending'))).toBe(false);
    expect(macCheckPassed({})).toBe(false);
  });

  it('runs the CI gate again only when it failed', () => {
    const gate = (status: string, conclusion: string | null) => ({
      check_runs: [{ id: 7, status, conclusion }],
    });
    expect(gateAction(gate('completed', 'failure'))).toEqual({ rerun: 7 });
    expect(gateAction(gate('completed', 'success'))).toBe('none');
    expect(gateAction(gate('in_progress', null))).toBe('wait');
    expect(gateAction({ check_runs: [] })).toBe('none');
  });

  it('writes no incremental data and no line numbers, which filled the disk', () => {
    const steps = [false, true].flatMap((bless) =>
      cargoSteps(scopeOf('all'), { ...opts, bless }).filter((s) => s.cmd[0] === 'cargo'),
    );
    expect(steps.length).toBeGreaterThan(0);
    for (const { env } of steps)
      expect(env).toMatchObject({ CARGO_INCREMENTAL: '0', CARGO_PROFILE_DEV_DEBUG: '0' });
  });

  it('calls only a commit it refuses an error, not trouble on the Mac', () => {
    expect(stopped(new Refused('on no branch'))).toEqual({
      state: 'error',
      description: 'on no branch',
    });
    expect(stopped(new NoRoom('only 20 GB free\nmore'))).toEqual({
      state: 'pending',
      description: 'waits for disk space: only 20 GB free',
    });
    expect(stopped('git fetch failed').state).toBe('pending');
  });

  it('leaves room on the disk', () => {
    expect(diskProblem(23e9, BUILD_BYTES.check)).toBe('');
    expect(diskProblem(20e9, BUILD_BYTES.check)).toMatch(/20\.0 GB free.*23\.0 GB needed/);
    expect(diskProblem(14e9, 0)).not.toBe('');
    const room = (answer: string) => diskProblem(20e9, buildOf(scopeOf(answer)));
    expect(room('-p captain-desktop -p captain-web')).toBe('');
    expect(room('-p captain-cli -p captain-daemon')).toBe('');
    expect(room('-p captain-daemon -p captain-desktop')).not.toBe('');
    expect(room('all')).not.toBe('');
    expect(inTwoHalves(scopeOf('all'), 20e9)).toBe(true);
    expect(inTwoHalves(scopeOf('all'), 23e9)).toBe(false);
    expect(inTwoHalves(scopeOf('-p captain-desktop'), 20e9)).toBe(false);
    expect(names('all')).toContain(DESKTOP_FIRST);
    // What it started with, less its build and what others write meanwhile (12/25).
    expect(stepProblem(23e9 - 10.3e9)).toBe('');
    expect(stepProblem(9e9)).toMatch(/10\.0 GB needed/);
    expect(keepBuild(16e9, 25e9)).toBe(true);
    expect(keepBuild(16e9, 24e9)).toBe(false);
    expect(keepBuild(41e9, 90e9)).toBe(false);
  });
});
