import { describe, expect, it } from 'vitest';
import {
  findRun,
  needsRetest,
  parsePull,
  refusal,
  testedAt,
  titles,
  undecided,
} from './merge-plan.ts';

const HEAD = 'a'.repeat(40);
const REPO = 'cwan209/captain-ide';
const pull = (over: object = {}) =>
  parsePull({
    state: 'open',
    merged: false,
    draft: false,
    mergeable_state: 'clean',
    head: { sha: HEAD, repo: { full_name: REPO } },
    ...over,
  });

describe('refusal', () => {
  it('lets a clean PR of this repository through', () => {
    expect(refusal(pull(), REPO)).toBeUndefined();
  });
  it.each([
    [{ merged: true, state: 'closed' }, 'merged already'],
    [{ state: 'closed' }, 'closed'],
    [{ draft: true }, 'draft'],
    [{ mergeable_state: 'blocked' }, "'blocked'"],
    [{ mergeable_state: 'unstable' }, "'unstable'"],
    [{ head: { sha: HEAD, repo: { full_name: 'someone/fork' } } }, 'fork'],
    [{ head: { sha: HEAD, repo: null } }, 'fork'],
  ])('refuses %j', (over, why) => {
    expect(refusal(pull(over), REPO)).toContain(why);
  });
  it('waits only for an open PR GitHub has not worked out', () => {
    expect(undecided(pull({ mergeable_state: 'unknown' }))).toBe(true);
    expect(undecided(pull({ mergeable_state: 'unknown', state: 'closed' }))).toBe(false);
    expect(undecided(pull())).toBe(false);
  });
});

describe('testedAt', () => {
  const run = (name: string, conclusion: string | null, started_at: string | null) => ({
    name,
    conclusion,
    started_at,
  });
  it('takes the newest green run of the Linux job', () => {
    const at = testedAt({
      check_runs: [
        run('rust (ubuntu-latest)', 'success', '2026-12-23T09:00:00Z'),
        run('rust (ubuntu-latest)', 'success', '2026-12-23T09:30:00Z'),
        run('rust (ubuntu-latest)', 'failure', '2026-12-23T09:40:00Z'),
        run('rust', 'success', '2026-12-23T09:50:00Z'),
      ],
    });
    expect(at?.toISOString()).toBe('2026-12-23T09:30:00.000Z');
  });
  it('reads a run that has not ended', () => {
    expect(testedAt({ check_runs: [run('rust (ubuntu-latest)', null, null)] })).toBeUndefined();
  });
  it('fails on an answer it does not know', () => {
    expect(() => testedAt({ message: 'Not Found' })).toThrow('no list');
  });
  it('knows nothing without a run', () => {
    expect(testedAt({ check_runs: [] })).toBeUndefined();
  });
});

describe('needsRetest', () => {
  const now = new Date('2026-12-23T10:00:00Z');
  const min = (n: number) => new Date(now.getTime() - n * 60_000);
  it.each([
    [min(11), ['fix: x'], true],
    [min(9), ['fix: x'], false],
    [min(300), [], false],
    [undefined, [], true],
  ])('%s with %j landed: %s', (tested, landed, want) => {
    expect(needsRetest(tested, landed, now)).toBe(want);
  });
});

it('shows a commit by its first line', () => {
  expect(titles([{ sha: HEAD, commit: { message: 'fix: x (#1)\n\nbody' } }])).toEqual([
    'fix: x (#1)',
  ]);
});

it("finds this re-test, not an older one or another PR's", () => {
  const run = (id: string, head: string, created_at: string) => ({
    display_title: `Re-test ${head}`,
    created_at,
    status: 'queued',
    conclusion: null,
    html_url: id,
  });
  const runs = {
    workflow_runs: [
      run('3', 'b'.repeat(40), '2026-12-23T10:02:00Z'),
      run('2', HEAD, '2026-12-23T10:01:00Z'),
      run('1', HEAD, '2026-12-23T08:00:00Z'),
    ],
  };
  expect(findRun(runs, HEAD, new Date('2026-12-23T10:00:00Z'))).toEqual({
    url: '2',
    conclusion: undefined,
  });
  expect(findRun(runs, HEAD, new Date('2026-12-23T10:01:30Z'))).toBeUndefined();
});
