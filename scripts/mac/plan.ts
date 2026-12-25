// What the Mac mini check (check.ts) runs for a commit, apart from running it.

/** The commit statuses check.ts writes; release.ts wants the full one on the commit it releases. */
export const STATUS = { scoped: 'mac-mini', full: 'mac-mini-full' } as const;

export interface Scope {
  /** `-p <crate>` arguments for the crates other than captain-desktop; empty: none of them. */
  others: string[];
  desktop: boolean;
  label: string;
}

export interface Step {
  name: string;
  /** `{repo}` stands for the checkout. */
  cmd: string[];
  env: Record<string, string>;
  /** A file of the checkout to feed in: the gpui-kit driver's script. */
  stdin?: string;
}

const DESKTOP = 'captain-desktop';
/** The step of a check with which its desktop half begins. */
export const DESKTOP_FIRST = 'desktop-clippy';

/** From rust-scope.py's answer: `all`, or `-p <crate> -p <crate>`. */
export function scopeOf(answer: string): Scope {
  if (answer === 'all')
    return { others: ['--workspace', '--exclude', DESKTOP], desktop: true, label: 'all crates' };
  if (!/^-p captain-[a-z-]+( -p captain-[a-z-]+)*$/.test(answer))
    throw new Error(`rust-scope.py said '${answer}'`);
  const crates = answer.split(' ').filter((w) => w !== '-p');
  return {
    others: crates.filter((c) => c !== DESKTOP).flatMap((c) => ['-p', c]),
    desktop: crates.includes(DESKTOP),
    label: crates.map((c) => c.replace('captain-', '')).join(' '),
  };
}

export function cargoSteps(
  scope: Scope,
  o: { jobs: number; screens: string; bless: boolean },
): Step[] {
  // Incremental data was 2.2 of 5.1 GB half-way through a check (12/25), on a disk that is often full,
  // and the next check tests other PRs, which change other code.
  // Line numbers in backtraces were a third of the rest; a failed test names its line without them.
  const base = {
    CARGO_BUILD_JOBS: String(o.jobs),
    CARGO_INCREMENTAL: '0',
    CARGO_PROFILE_DEV_DEBUG: '0',
  };
  const lint = ['--all-targets', '--locked', '--', '-D', 'warnings'];
  const desktop = ['-p', DESKTOP, '--features', 'driver'];
  const steps: Step[] = [];
  if (o.bless) {
    // Each harness compares only its own images, and the other tests have nothing to bless.
    const tests = ['--test', 'screens', '--test', 'pages_screens'];
    return [
      {
        name: 'bless',
        cmd: ['cargo', 'test', ...desktop, '--locked', '--no-fail-fast', ...tests],
        env: { ...base, CAPTAIN_DESKTOP_BLESS: '1', CAPTAIN_DESKTOP_SCREENS_OUT: o.screens },
      },
    ];
  }
  if (scope.others.length > 0)
    steps.push(
      { name: 'clippy', cmd: ['cargo', 'clippy', ...scope.others, ...lint], env: base },
      {
        name: 'test',
        cmd: ['cargo', 'test', ...scope.others, '--locked', '--no-fail-fast'],
        env: base,
      },
    );
  if (scope.desktop)
    steps.push(
      { name: DESKTOP_FIRST, cmd: ['cargo', 'clippy', ...desktop, ...lint], env: base },
      // Unit tests, headless UI tests, and the driver runs whose Metal screenshots must match
      // tests/screens/macos/.
      {
        name: 'desktop-test',
        cmd: ['cargo', 'test', ...desktop, '--locked', '--no-fail-fast'],
        env: { ...base, CAPTAIN_DESKTOP_SCREENS_OUT: o.screens },
      },
      {
        name: 'demo-build',
        cmd: ['cargo', 'build', ...desktop, '--locked', '--bin', 'captain-desktop-demo'],
        env: base,
      },
      // The real app in a real window, driven by the same commands.
      {
        name: 'demo-driver',
        cmd: ['{repo}/rust/target/debug/captain-desktop-demo'],
        env: { GPUI_KIT_DRIVER: 'stdin', GPUI_KIT_DRIVER_SIZE: '1024x640' },
        stdin: 'rust/crates/captain-desktop/tests/e2e/demo.driver',
      },
    );
  return steps;
}

/**
 * What went wrong in a driver run. `find` succeeds with nothing found too, so each label the script
 * looks for must be in the replies. The script is the tested commit's own: a PR that rewords the app
 * rewords it there.
 */
export function driverProblems(replies: string, script: string): string[] {
  const labels = [...script.matchAll(/^find label:"(.+)"$/gm)].flatMap((m) => m[1] ?? []);
  return [
    ...(labels.length === 0 ? ['the driver script looks for nothing'] : []),
    ...labels.filter((l) => !replies.includes(l)).map((l) => `missing reply: ${l}`),
    ...(replies.includes('"ok":false') ? ['a driver step failed'] : []),
  ];
}

/** The tests a `cargo test` log says failed: nobody reads the log of a check nobody started. */
export function failedTests(log: string): string[] {
  return [...log.matchAll(/^test (\S+) \.\.\. FAILED$/gm)].flatMap((m) => m[1] ?? []);
}

/** More failures than this are no accident. */
const RETRY_MAX = 3;

/**
 * The command that runs only the tests that failed in `log` once more, one at a time; undefined when
 * that says nothing: the build failed, something hung, or too much is red.
 */
export function retryOf(step: Step, log: string): Step | undefined {
  const failed = [...new Set(failedTests(log))];
  if (step.cmd[1] !== 'test' || failed.length === 0 || failed.length > RETRY_MAX) return undefined;
  if (hangingTests(log).length > 0) return undefined;
  const only = ['--', '--exact', '--test-threads=1', ...failed];
  return { ...step, name: `${step.name}-again`, cmd: [...step.cmd, ...only] };
}

/** Whether each of `tests` ran in `log` and passed. */
export function allPassed(tests: string[], log: string): boolean {
  return failedTests(log).length === 0 && tests.every((t) => log.includes(`\ntest ${t} ... ok\n`));
}

/** The tests a killed `cargo test` was still running: it names each one that takes over a minute. */
export function hangingTests(log: string): string[] {
  const slow = [...log.matchAll(/^test (\S+) has been running for over 60 seconds$/gm)];
  return slow.flatMap((m) => m[1] ?? []).filter((name) => !log.includes(`\ntest ${name} ... `));
}

/** `pid` and everything it started, from `ps -axo pid=,ppid=`: killing cargo leaves its test alive. */
export function processTree(ps: string, pid: number): number[] {
  const rows = ps.split('\n').map((l) => l.trim().split(/\s+/).map(Number));
  const tree = [pid];
  for (const parent of tree)
    tree.push(
      ...rows.flatMap(([child, of]) => (of === parent && child !== undefined ? child : [])),
    );
  return tree;
}

/**
 * The environment without what would point a test at the caller's world: git hooks export GIT_DIR
 * (see rust/scripts/clean-git-env.sh), and a Captain agent's shell carries CAPTAIN_HOME.
 */
export function cleanEnv(env: NodeJS.ProcessEnv): NodeJS.ProcessEnv {
  return Object.fromEntries(
    Object.entries(env).filter(([k]) => !/^(GIT_|CAPTAIN_|RUSTFLAGS$|CARGO_TARGET_DIR$)/.test(k)),
  );
}

const field = (o: unknown, key: string): unknown =>
  typeof o === 'object' && o !== null ? (o as Record<string, unknown>)[key] : undefined;

/** The head of an open PR (GitHub's `GET /repos/{repo}/pulls/{n}`, unparsed) from the repository `ours` names. */
export function pullHead(pr: unknown, ours: readonly string[]): string {
  const head = field(pr, 'head');
  const from = String(field(field(head, 'repo'), 'full_name'));
  // Its code would run on Luke's machine as Luke.
  if (!ours.includes(from))
    throw new Error(`the PR comes from ${from}, not ${ours.join(' or ')}: never run a fork here`);
  return String(field(head, 'sha'));
}

/** Whether a commit's combined status (`GET /repos/{repo}/commits/{sha}/status`) has a green full check. */
export function macCheckPassed(combined: unknown): boolean {
  const list: unknown =
    typeof combined === 'object' && combined !== null && 'statuses' in combined
      ? combined.statuses
      : undefined;
  // The combined status holds the newest one per context.
  return (
    Array.isArray(list) &&
    list.some((s: { context?: unknown; state?: unknown } | null) => {
      return s?.context === STATUS.full && s.state === 'success';
    })
  );
}

/**
 * What to do with CI's `checks` job once the Mac check passed (`GET …/check-runs?check_name=checks`).
 * It fails while `mac-mini` is not green, so a failed one runs again. One still running may have read
 * the status already: look again later. None yet, or a green one, needs nothing.
 */
export function gateAction(checkRuns: unknown): 'none' | 'wait' | { rerun: number } {
  const list = field(checkRuns, 'check_runs');
  const gate: unknown = Array.isArray(list) ? list[0] : undefined;
  if (gate === undefined) return 'none';
  if (field(gate, 'status') !== 'completed') return 'wait';
  const id = field(gate, 'id');
  return field(gate, 'conclusion') === 'failure' && typeof id === 'number' ? { rerun: id } : 'none';
}

const GB = 1e9;
/** What must stay free on the Mac for its owner. */
export const RESERVE = 15 * GB;
/**
 * Below this a check that runs stops before its next step. Lower than RESERVE, because the build is on
 * the disk by then: one that had passed all tests was thrown away for the last GB (12/25).
 */
const FLOOR = 10 * GB;
/**
 * The build of every crate with its tests came to 9.7 GB with line numbers, which a check no longer
 * writes and which are a third of it (12/25); a release build to 5.5 GB (12/22).
 */
export const BUILD_BYTES = { check: 8 * GB, desktop: 5 * GB, release: 6 * GB } as const;

/** What a check of `scope` writes: only the daemon and the desktop together need the most. */
export function buildOf(scope: Scope): number {
  const daemon = scope.others.some((w) => w !== '-p' && w !== 'captain-web');
  return daemon && scope.desktop ? BUILD_BYTES.check : BUILD_BYTES.desktop;
}

/**
 * Whether a check of `scope` deletes its build before it comes to the desktop: slower, as what the two
 * share is compiled twice, but the largest build on the disk is then the desktop's, 6.8 GB (12/25).
 */
export function inTwoHalves(scope: Scope, free: number): boolean {
  return scope.desktop && diskProblem(free, buildOf(scope)) !== '';
}

/** Free space a kept build must leave: enough for any other job here, the nightly's 23 GB above all. */
export const KEPT_FREE = 25 * GB;
/** Cargo never deletes what older commits left in a build: past this, start over. */
const KEPT_MAX = 40 * GB;

/**
 * Whether a check leaves its build of `size` bytes for the next one: a cold build costs minutes, a
 * full disk stops everyone on this Mac. `free` is what is left with the build in place.
 */
export function keepBuild(size: number, free: number): boolean {
  return size <= KEPT_MAX && free >= KEPT_FREE;
}

/** The Mac has no room for a check, which says nothing about the PR. */
export class NoRoom extends Error {}
/** The commit itself may not be checked here, until its PR gets a new one. */
export class Refused extends Error {}

/** How the status of a check that could not run begins; watch-plan.ts takes both again by itself. */
export const WAITS = { room: 'waits for disk space', retry: 'could not run, tries again' } as const;

/**
 * The status after `e` stopped a check. Only a refused commit is an error: Quoll calls its owner
 * for a red check (Luke 12/25), and nobody can mend a full disk or a lost network in a PR.
 */
export function stopped(e: unknown): { state: 'pending' | 'error'; description: string } {
  const why = (e instanceof Error ? e.message : String(e)).split('\n')[0] ?? '';
  if (e instanceof Refused) return { state: 'error', description: why };
  return {
    state: 'pending',
    description: `${e instanceof NoRoom ? WAITS.room : WAITS.retry}: ${why}`,
  };
}

/** Why a build may not start with `free` bytes left and `need` more to write, '' when it may. */
export function diskProblem(free: number, need: number): string {
  return short(free, need + RESERVE);
}

/** Why a check that runs may not go on with `free` bytes left, '' when it may. */
export function stepProblem(free: number): string {
  return short(free, FLOOR);
}

function short(free: number, need: number): string {
  if (free >= need) return '';
  const gb = (n: number) => (n / GB).toFixed(1);
  return `only ${gb(free)} GB free on this Mac, ${gb(need)} GB needed: free some space first`;
}
