import { describe, expect, it } from 'vitest';
import {
  ahead,
  findRun,
  inBuild,
  labelOf,
  notFrom,
  parsePull,
  refusal,
  takenBy,
  testedAt,
  titles,
  undecided,
} from './merge-plan.ts';

const HEAD = 'a'.repeat(40);
const REPO = 'me/x';
const OURS = [REPO, 'me/renamed'];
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
    expect(refusal(pull(), OURS)).toBeUndefined();
    const renamed = { sha: HEAD, repo: { full_name: 'me/renamed' } };
    expect(refusal(pull({ head: renamed }), OURS)).toBeUndefined();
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
    expect(refusal(pull(over), OURS)).toContain(why);
  });
  it('waits only for an open PR GitHub has not worked out', () => {
    expect(undecided(pull({ mergeable_state: 'unknown' }))).toBe(true);
    expect(undecided(pull({ mergeable_state: 'unknown', state: 'closed' }))).toBe(false);
    expect(undecided(pull())).toBe(false);
  });
});

describe('testedAt', () => {
  const run = (
    name: string,
    conclusion: string | null,
    started_at: string | null,
    push = started_at,
  ) => ({ name, conclusion, started_at, check_suite: { id: push } });
  it('takes the newest green run of the Linux job', () => {
    const at = testedAt({
      check_runs: [
        run('rust (ubuntu-latest)', 'success', '2026-12-23T09:00:00Z'),
        run('rust (ubuntu-latest)', 'success', '2026-12-23T09:30:00Z'),
        run('rust (ubuntu-latest)', 'failure', '2026-12-23T09:40:00Z'),
        run('rust', 'success', '2026-12-23T09:50:00Z'),
      ],
    });
    expect(at?.toISOString()).toBe('2026-12-23T09:29:00.000Z');
  });
  it('counts from the first job of the push: that is when GitHub merged it into main', () => {
    const at = testedAt({
      check_runs: [
        run('changes', 'success', '2026-12-23T09:10:00Z', 'old'),
        run('changes', 'success', '2026-12-23T09:20:00Z', 'new'),
        run('rust (ubuntu-latest)', 'success', '2026-12-23T09:30:00Z', 'new'),
      ],
    });
    expect(at?.toISOString()).toBe('2026-12-23T09:19:00.000Z');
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

it('knows the files the Rust check depends on', () => {
  expect(inBuild('rust/Cargo.lock')).toBe(true);
  expect(inBuild('packages/protocol/api/1.51.0.json')).toBe(true);
  expect(inBuild('docs/ARCHITECTURE.md')).toBe(false);
});

it('tells the PRs it tested from what else landed', () => {
  expect(notFrom(['fix: a (#1)', 'fix: b (#21)', 'fix: #1 again'], ['1', '2'])).toEqual([
    'fix: b (#21)',
    'fix: #1 again',
  ]);
});

describe('ahead', () => {
  const now = new Date('2026-12-23T10:00:00Z');
  const run = (label: string, status: string, conclusion: string | null, ended = '09:59:30') => ({
    display_title: `Re-test ${label}`,
    status,
    conclusion,
    updated_at: `2026-12-23T${ended}Z`,
    html_url: 'its run',
  });
  const older = new Date('2026-12-23T09:50:00Z');
  const since = new Date('2026-12-23T09:55:00Z');
  const of = (...workflow_runs: object[]) => ahead({ workflow_runs }, ['5', '6'], since, now);
  it('takes what runs and what just passed', () => {
    expect(
      of(
        run(labelOf(['12', '3'], ['9'], older, 1), 'in_progress', null),
        run(labelOf(['4'], [], older, 1), 'completed', 'success'),
      ),
    ).toEqual(['3', '4', '12']);
  });
  it('leaves out what failed, what is long over and its own PRs', () => {
    expect(
      of(
        run(labelOf(['1'], [], older, 1), 'completed', 'failure'),
        run(labelOf(['2'], [], older, 1), 'completed', 'success', '09:50:00'),
        run(labelOf(['5'], [], older, 1), 'queued', null),
      ),
    ).toEqual([]);
  });
  it('counts a merge that was started again from its new start', () => {
    const again = new Date('2026-12-23T09:58:00Z');
    expect(
      of(
        run(labelOf(['3', '7'], ['5'], again, 1), 'in_progress', null),
        run(labelOf(['3', '7'], [], older, 1), 'completed', 'success'),
        run(labelOf(['4'], [], older, 1), 'in_progress', null),
      ),
    ).toEqual(['4']);
  });
  it('waits for older merges only, so that two never wait for each other', () => {
    const younger = new Date('2026-12-23T09:56:00Z');
    expect(of(run(labelOf(['7'], [], younger, 1), 'in_progress', null))).toEqual([]);
    expect(of(run(labelOf(['7'], ['6'], older, 3), 'in_progress', null))).toEqual(['7']);
  });
  it('names the older merge that is landing a PR, not one that only tests beside it', () => {
    const taken = (label: string, status = 'in_progress') =>
      takenBy({ workflow_runs: [run(label, status, null)] }, '5', since, now);
    expect(taken(labelOf(['4', '5'], [], older, 2))).toBe('its run');
    expect(taken(labelOf(['4'], ['5'], older, 2))).toBeUndefined();
    expect(taken(labelOf(['5'], [], now, 1))).toBeUndefined();
    expect(taken(labelOf(['5'], [], older, 1), 'completed')).toBeUndefined();
  });
  it('reads the label of a script from before the attempts', () => {
    expect(of(run('#7 at 2026-12-23T09:50:00.000Z with #1', 'in_progress', null))).toEqual(['7']);
  });
});

it('shows a commit by its first line', () => {
  expect(titles([{ sha: HEAD, commit: { message: 'fix: x (#1)\n\nbody' } }])).toEqual([
    'fix: x (#1)',
  ]);
});

it('finds this re-test by its label', () => {
  const run = (label: string, status: string, conclusion: string | null) => ({
    display_title: `Re-test ${label}`,
    status,
    conclusion,
    html_url: label,
  });
  const runs = {
    workflow_runs: [
      run('#1 at 10:02', 'queued', null),
      run('#1 #2 at 10:01', 'completed', 'failure'),
    ],
  };
  expect(findRun(runs, '#1 at 10:02')).toEqual({ url: '#1 at 10:02', conclusion: undefined });
  expect(findRun(runs, '#1 #2 at 10:01')?.conclusion).toBe('failure');
  expect(findRun(runs, '#1 at 09:00')).toBeUndefined();
});
