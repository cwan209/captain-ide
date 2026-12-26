import { describe, expect, it } from 'vitest';
import { before, commits, failedJobs, failures, report, suspects } from './red-main-plan.ts';

const SHA = 'a'.repeat(40);
const WORKER = 'test/blackbox/cases/git/worker-pr.test.ts > a worker opens its PR';
const CODE = 'test/blackbox/cases/git/code.test.ts > a tree';
const bot = (body: string) => ({ user: { login: 'github-actions[bot]' }, body });

describe('failedJobs', () => {
  it('leaves out green jobs and those that only sum up others', () => {
    const jobs = [
      { id: 1, name: 'blackbox-rust (1/3)', conclusion: 'success' },
      { id: 2, name: 'blackbox-rust (2/3)', conclusion: 'failure' },
      { id: 3, name: 'blackbox-rust', conclusion: 'failure' },
      { id: 4, name: 'hourly-report', conclusion: null },
    ];
    expect(failedJobs({ jobs })).toEqual([{ id: 2, name: 'blackbox-rust (2/3)' }]);
  });
});

describe('failures', () => {
  it('finds the tests of vitest and cargo, each once', () => {
    const log = [
      `2026-12-26T04:47:01.1234567Z \x1b[41m FAIL \x1b[49m ${WORKER}`,
      `2026-12-26T04:47:02.1234567Z  FAIL  ${WORKER}`,
      '2026-12-26T04:47:03.1234567Z test domains::git::hands_on ... FAILED',
      '2026-12-26T04:47:04.1234567Z test domains::git::pushes ... ok',
    ].join('\n');
    expect(failures('x', log)).toEqual([WORKER, 'domains::git::hands_on']);
  });

  it('names the job when its log names no test', () => {
    expect(failures('rust (ubuntu-latest)', 'error: unused variable')).toEqual([
      'job rust (ubuntu-latest)',
    ]);
  });
});

describe('before', () => {
  it("reads CI's own posts and nobody else's", () => {
    const posts = [
      bot(`Heavy CI on main is red at ${'b'.repeat(40)}.\n\n- \`${CODE}\`\n- fix: x (#1)`),
      bot(`Heavy CI on main is red at ${SHA}.\n\n- \`${WORKER}\``),
      { user: { login: 'someone' }, body: `Heavy CI on main is red at ${'c'.repeat(40)}.` },
      bot('Something else'),
    ];
    expect(before(posts)).toEqual({ sha: SHA, failed: new Set([CODE, WORKER]) });
    expect(before([])).toEqual({ sha: undefined, failed: new Set() });
  });
});

describe('suspects', () => {
  const log = [
    '\0docs: words (#1)\n\ndocs/a.md\n',
    '\0fix(desktop): a button (#2)\n\nrust/crates/captain-desktop/src/a.rs\n',
    '\0fix(git): a (#3)\n\nrust/crates/captain-daemon/src/a.rs\n',
    '\0feat(git): b (#4)\n\nrust/crates/captain-daemon/src/b.rs\ntest/blackbox/cases/git/worker-pr.test.ts\n',
  ].join('');
  const prs = (failed: string[]) => suspects(commits(log), failed).map((c) => c.pr);

  it('puts the commit that changed the failing test first and leaves out what the suite never runs', () => {
    expect(prs([WORKER])).toEqual(['4', '3']);
  });

  it('keeps the desktop app for a red Rust job', () => {
    expect(prs(['job rust (ubuntu-latest)'])).toEqual(['2', '3', '4']);
  });

  it('separates new failures from known ones and names the branches', () => {
    const text = report(
      [WORKER, CODE],
      new Set([CODE]),
      suspects(commits(log), [WORKER]),
      (pr) => `b${pr}`,
    );
    expect(text).toContain(`for the first time**\n- \`${WORKER}\`\n`);
    expect(text).toContain('- feat(git): b (#4), branch `b4`, **changed the failing test file**\n');
    expect(text).toContain('- fix(git): a (#3), branch `b3`\n');
    expect(text).toContain(`**Still failing**\n- \`${CODE}\`\n`);
  });

  it('blames nobody when nothing that landed can be the cause', () => {
    expect(report([WORKER], new Set(), [], () => '')).toContain('a test that races');
  });
});
