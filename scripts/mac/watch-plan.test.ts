import { describe, expect, it } from 'vitest';
import { failedTests, NoRoom, Refused, stopped } from './plan.ts';
import { eligible, linuxGreen, nextCheck, wanted } from './watch-plan.ts';

const now = Date.parse('2026-12-22T20:00:00Z');
const pr = (over: object = {}) => ({
  number: 7,
  draft: false,
  user: { login: 'cwan209' },
  base: { ref: 'main' },
  head: { sha: 'abc', repo: { full_name: 'me/x' } },
  ...over,
});
const status = (state: string, description: string, updated_at = '2026-12-22T19:55:00Z') => ({
  statuses: [
    { context: 'other', state: 'pending', description: 'x', updated_at },
    { context: 'mac-mini', state, description, updated_at },
  ],
});

describe('Mac mini watcher', () => {
  it("takes our own PRs to main, never a fork's or a stranger's", () => {
    const ours = ['me/x', 'me/renamed'];
    expect(eligible(pr(), ours)).toEqual({ number: 7, sha: 'abc' });
    const renamed = { sha: 'abc', repo: { full_name: 'me/renamed' } };
    expect(eligible(pr({ head: renamed }), ours)).toEqual({ number: 7, sha: 'abc' });
    const fork = { sha: 'abc', repo: { full_name: 'you/x' } };
    expect(eligible(pr({ head: fork }), ours)).toBeUndefined();
    expect(eligible(pr({ head: { sha: 'abc', repo: null } }), ours)).toBeUndefined();
    expect(eligible(pr({ user: { login: 'you' } }), ours)).toBeUndefined();
    expect(eligible(pr({ draft: true }), ours)).toBeUndefined();
    expect(eligible(pr({ base: { ref: 'topic' } }), ours)).toBeUndefined();
    expect(eligible(null, ours)).toBeUndefined();
  });

  it('reads from the status whether a check is wanted, and how', () => {
    const how = (...a: Parameters<typeof status>) => wanted(status(...a), now)?.how;
    expect(how('pending', 'run scripts/mac/check.ts 7 on the Mac mini')).toBe('batch');
    expect(how('pending', 'check it alone: failed (test)')).toBe('alone');
    expect(how('pending', 'conflicts with PRs it was to be checked with')).toBe('batch');
    expect(how('success', 'passed')).toBeUndefined();
    expect(how('failure', 'failed: test')).toBeUndefined();
    expect(wanted({ statuses: [] }, now)).toBeUndefined();
  });

  it('comes back to a check that was killed or could not run, later', () => {
    const how = (...a: Parameters<typeof status>) => wanted(status(...a), now)?.how;
    expect(how('pending', 'running on the Mac mini')).toBeUndefined();
    expect(how('pending', 'running on the Mac mini', '2026-12-22T19:00:00Z')).toBe('batch');
    for (const e of [new Error('network lost'), new Refused('on no branch')]) {
      const { state, description } = stopped(e);
      expect(how(state, description)).toBeUndefined();
      expect(how(state, description, '2026-12-22T19:00:00Z')).toBe('alone');
    }
    const { state, description } = stopped(new NoRoom('only 20 GB free'));
    expect(how(state, description)).toBe('batch');
  });

  it('waits for the Linux checks, except the one that waits for the Mac', () => {
    const run = (name: string, conclusion: string | null) => ({ name, conclusion });
    const green = [run('rust', 'success'), run('lint', 'skipped'), run('checks', 'failure')];
    expect(linuxGreen({ check_runs: green })).toBe(true);
    expect(linuxGreen({ check_runs: [...green, run('ui', null)] })).toBe(false);
    expect(linuxGreen({ check_runs: [...green, run('ui', 'failure')] })).toBe(false);
    expect(linuxGreen({ check_runs: [run('checks', 'failure')] })).toBe(false);
  });

  it('checks the longest waiting first, in a batch unless it has to be alone', () => {
    const c = (number: number, since: number, how: 'batch' | 'alone') => ({ number, since, how });
    expect(nextCheck([])).toEqual([]);
    expect(nextCheck([c(1, 30, 'batch'), c(2, 20, 'alone'), c(3, 10, 'batch')])).toEqual([3, 1]);
    expect(nextCheck([c(1, 30, 'batch'), c(2, 5, 'alone'), c(3, 10, 'batch')])).toEqual([2]);
    const many = Array.from({ length: 12 }, (_, i) => c(i, i, 'batch'));
    expect(nextCheck(many)).toEqual([0, 1, 2, 3, 4, 5, 6, 7]);
  });

  it('names the tests that failed', () => {
    const log =
      'test a::b ... ok\ntest c::d ... FAILED\ntest e ... FAILED\n\nfailures:\n    c::d\n';
    expect(failedTests(log)).toEqual(['c::d', 'e']);
    expect(failedTests('error: could not compile')).toEqual([]);
  });
});
