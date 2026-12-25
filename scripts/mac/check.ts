// The macOS half of CI, on Luke's Mac mini (Luke 12/22: GitHub had no macOS runner for hours, so it
// runs only the Linux part). Tests one pushed commit in a checkout of its own and records the result
// on that commit as a GitHub status, which a PR shows beside its checks:
//
//   node scripts/mac/check.ts 950             # a PR's head: the crates it can affect  → `mac-mini`
//   node scripts/mac/check.ts 950 951 952     # several at once, merged onto main; a pass is for each
//   node scripts/mac/check.ts <sha> --full    # every crate, what a release needs  → `mac-mini-full`
//   node scripts/mac/check.ts 950 --bless     # render the screenshot baselines again; no status
//
// One check runs at a time (a run slot's `mac-check` lock, test/runs), first come first served, at low
// priority and on part of the cores, because Luke works on this machine. The checkout
// (--dir, default ~/repos/captain-mac-check) stays, and so does its build, 8 GB and growing, until
// the disk runs short (kept-build.ts). A check does not start, or stops between steps, when it does.
//
// Several PRs save time when many wait. A PR that conflicts with those before it is left out, and a
// red run says nothing about any one of them: they go back to pending, to be checked alone.
//
// It runs the commit's own code as this user, so it takes commits of this repository only, never a
// fork's PR. It kills nothing but the commands it started.
import { execFileSync, spawn, spawnSync } from 'node:child_process';
import { closeSync, existsSync, mkdirSync, openSync, readFileSync, writeFileSync } from 'node:fs';
import { availableParallelism } from 'node:os';
import { join, resolve } from 'node:path';
import { parseArgs } from 'node:util';
import { acquireRun, lockForRun } from '../../test/runs/runs.ts';
import { OUR_NAMES, RELEASE_REPO } from '../release/ci-run.ts';
import { buildBytes, CHECK_DIR, dropBuild, freeBytes } from './kept-build.ts';
import {
  BUILD_BYTES,
  buildOf,
  cargoSteps,
  cleanEnv,
  DESKTOP_FIRST,
  diskProblem,
  driverProblems,
  failedTests,
  gateAction,
  allPassed,
  hangingTests,
  inTwoHalves,
  retryOf,
  keepBuild,
  NoRoom,
  processTree,
  pullHead,
  Refused,
  scopeOf,
  STATUS,
  stepProblem,
  stopped,
  type Scope,
  type Step,
} from './plan.ts';

/** Before this commit the desktop tests opened real tabs in the browser of whoever ran them (#942). */
const SAFE_SINCE = '951007f6';
/** The longest step took 5 minutes warm, about 15 cold on the loaded Mac. */
const STEP_LIMIT_MIN = 25;

const { values, positionals } = parseArgs({
  allowPositionals: true,
  options: {
    dir: { type: 'string', default: CHECK_DIR },
    full: { type: 'boolean', default: false },
    bless: { type: 'boolean', default: false },
    'no-status': { type: 'boolean', default: false },
  },
});
if (positionals.length === 0 || (positionals.length > 1 && (values.full || values.bless)))
  throw new Error(
    'usage: check.ts <PR number | full commit sha> [--full] [--bless] [--no-status]\n' +
      '       check.ts <PR number> <PR number>… [--no-status]',
  );
if (process.platform !== 'darwin') throw new Error('this is the macOS check: run it on a Mac');

const dir = resolve(values.dir);
const say = (line: string) => process.stdout.write(`${new Date().toISOString()} ${line}\n`);
const gb = (bytes: number) => `${(bytes / 1e9).toFixed(1)} GB`;
const env = cleanEnv(process.env);
const gh = (...args: string[]): unknown =>
  JSON.parse(execFileSync('gh', ['api', ...args], { encoding: 'utf8', env })) as unknown;
const git = (...args: string[]) =>
  execFileSync('git', ['-C', dir, ...args], { encoding: 'utf8', env }).trim();

interface Target {
  name: string;
  sha: string;
}
const wanted = positionals.map((name): Target => {
  const sha = /^\d{1,7}$/.test(name)
    ? pullHead(gh(`repos/${RELEASE_REPO}/pulls/${name}`), OUR_NAMES)
    : name;
  if (!/^[0-9a-f]{40}$/.test(sha)) throw new Error(`${sha}: expected a PR number or a full sha`);
  return { name, sha };
});
const batch = wanted.length > 1;

const context = values.full ? STATUS.full : STATUS.scoped;
type State = 'pending' | 'success' | 'failure' | 'error';
function status(targets: Target[], state: State, description: string): void {
  if (values.bless || values['no-status']) return;
  for (const { sha } of targets)
    gh(
      ...['-X', 'POST', `repos/${RELEASE_REPO}/statuses/${sha}`, '-f', `state=${state}`],
      ...['-f', `context=${context}`, '-f', `description=${description.slice(0, 140)}`],
    );
}

/** Throws when the disk has no room for `need` more bytes. */
function needDisk(need: number): void {
  const problem = diskProblem(freeBytes(), need);
  if (problem !== '') throw new NoRoom(problem);
}

/** Room for the whole build, of which a kept one is already on the disk. */
function needBuildRoom(build: number): void {
  const kept = buildBytes(dir);
  const missing = Math.max(0, build - kept);
  if (kept > 0 && diskProblem(freeBytes(), missing) !== '') {
    dropBuild(dir);
    say('deleted the kept build: the disk runs short');
    needDisk(build);
    return;
  }
  needDisk(missing);
  say(kept > 0 ? `goes on from a kept build of ${gb(kept)}` : 'builds from nothing');
}

/** Check out what to test, refusing a commit GitHub has only from a fork; what is in it. */
function checkout(): Target[] {
  if (!existsSync(join(dir, '.git')))
    execFileSync('git', ['clone', '--quiet', `https://github.com/${RELEASE_REPO}.git`, dir], {
      env,
    });
  // Branches only: refs/pull/* would bring in forks' commits.
  git('fetch', '--quiet', '--prune', 'origin', '+refs/heads/*:refs/remotes/origin/*');
  for (const { sha } of wanted) {
    if (git('branch', '-r', '--contains', sha) === '')
      throw new Refused(`${sha} is on no branch of ${RELEASE_REPO}`);
    try {
      git('merge-base', '--is-ancestor', SAFE_SINCE, sha);
    } catch {
      throw new Refused(`${sha} predates ${SAFE_SINCE} (#942): merge main into it first`);
    }
  }
  // New pictures of a --bless stay behind untracked, and git merges nothing over them (12/25). What
  // git ignores stays, the kept build above all.
  git('clean', '--quiet', '-d', '--force');
  const [first] = wanted;
  if (!batch && first !== undefined) {
    git('checkout', '--quiet', '--force', '--detach', first.sha);
    return wanted;
  }
  git('checkout', '--quiet', '--force', '--detach', 'origin/main');
  const who = ['-c', 'user.name=mac-check', '-c', 'user.email=mac-check@localhost'];
  // Each PR may keep a file under the limit and two of them together not, and main is red for all
  // once both are merged (12/23). When main is over it already, no PR is to blame.
  const sized = filesFit();
  return wanted.filter(({ name, sha }) => {
    const before = git('rev-parse', 'HEAD');
    try {
      git(...who, 'merge', '--quiet', '--no-ff', '-m', `check ${name}`, sha);
    } catch {
      git('reset', '--quiet', '--hard');
      say(`${name}: conflicts with main or the PRs before it; left out`);
      return false;
    }
    if (!sized || filesFit()) return true;
    git('reset', '--quiet', '--hard', before);
    say(`${name}: with the PRs before it a file is over the size limit; left out`);
    return false;
  });
}

function filesFit(): boolean {
  const cwd = join(dir, 'rust');
  return spawnSync('sh', ['scripts/file-size.sh'], { cwd, env, stdio: 'inherit' }).status === 0;
}

function scope(): Scope {
  if (values.full) return scopeOf('all');
  const files = git('diff', '--name-only', 'origin/main...HEAD');
  return scopeOf(
    execFileSync('python3', ['.github/scripts/rust-scope.py'], {
      cwd: dir,
      env,
      input: `${files}\n`,
      encoding: 'utf8',
    }).trim(),
  );
}

/** Run one command with its output in `log`; how it ended, '' when well. */
function run(step: Step, log: string, cwd: string): Promise<string> {
  const out = openSync(log, 'w');
  const stdin = step.stdin === undefined ? 'ignore' : openSync(join(dir, step.stdin), 'r');
  // nice: the machine's owner comes first.
  const child = spawn('nice', ['-n', '10', ...step.cmd], {
    cwd,
    env: { ...env, ...step.env },
    stdio: [stdin, out, out],
  });
  return new Promise((done) => {
    let late = false;
    const limit = setTimeout(() => {
      late = true;
      const ps = execFileSync('ps', ['-axo', 'pid=,ppid='], { encoding: 'utf8' });
      for (const pid of child.pid === undefined ? [] : processTree(ps, child.pid))
        try {
          process.kill(pid, 'SIGKILL');
        } catch {
          // Gone already.
        }
    }, STEP_LIMIT_MIN * 60_000);
    const end = (why: string) => {
      clearTimeout(limit);
      closeSync(out);
      if (typeof stdin === 'number') closeSync(stdin);
      done(why);
    };
    child.once('error', (e) => {
      end(e.message);
    });
    child.once('close', (code, signal) => {
      if (late) end(`stopped after ${String(STEP_LIMIT_MIN)} min`);
      else end(code === 0 ? '' : `ended with ${signal ?? `code ${String(code)}`}`);
    });
  });
}

const slot = await acquireRun({ kind: 'mac-check', exclusive: ['mac-check'], log: say });
const report = slot.reportDir;
let failed: string[] = [];
const broken: string[] = [];
/** Failed among all the others and passed by themselves: named in the status, for someone to mend. */
const flaky: string[] = [];
let tested = wanted;
const started = Date.now();
try {
  status(wanted, 'pending', 'running on the Mac mini');
  tested = checkout();
  status(
    wanted.filter((t) => !tested.includes(t)),
    'pending',
    'conflicts with PRs it was to be checked with: run scripts/mac/check.ts on it alone',
  );
  if (tested.length === 0) throw new Error('nothing left to test');
  const what = scope();
  const halves = inTwoHalves(what, freeBytes() + buildBytes(dir));
  needBuildRoom(halves ? BUILD_BYTES.desktop : buildOf(what));
  say(
    `${tested.map((t) => `${t.name} (${t.sha})`).join(', ')}: ${what.label}; logs and screenshots in ${report}`,
  );
  const jobs = Math.max(2, Math.floor(availableParallelism() / 2));
  const steps = cargoSteps(what, { jobs, screens: join(report, 'screens'), bless: values.bless });
  for (const step of steps) {
    if (halves && step.name === DESKTOP_FIRST) {
      dropBuild(dir);
      say('deleted the build of the other crates, to have room for the desktop');
    }
    const log = join(report, `${step.name}.log`);
    // The driver writes its screenshots and recording to the directory it runs in.
    const cwd = step.stdin === undefined ? join(dir, 'rust') : join(report, 'real');
    mkdirSync(cwd, { recursive: true });
    const full = stepProblem(freeBytes());
    if (full !== '') throw new NoRoom(full);
    const t = Date.now();
    say(`${step.name}: ${step.cmd.join(' ')}`);
    // The driver opens a real window, which other tests on this Mac do too: one at a time.
    const freeDesktop =
      step.stdin === undefined ? undefined : await lockForRun(slot, 'desktop', { log: say });
    const cmd = step.cmd.map((c) => c.replace('{repo}', dir));
    let why = await run({ ...step, cmd }, log, cwd).finally(() => freeDesktop?.());
    if (step.stdin !== undefined && why === '')
      why = driverProblems(
        readFileSync(log, 'utf8'),
        readFileSync(join(dir, step.stdin), 'utf8'),
      ).join('; ');
    const again = why === '' ? undefined : retryOf(step, readFileSync(log, 'utf8'));
    if (again !== undefined) {
      const names = [...new Set(failedTests(readFileSync(log, 'utf8')))];
      say(`${step.name}: ${names.join(', ')} failed, once more by itself`);
      const second = join(report, `${again.name}.log`);
      if (
        (await run(again, second, cwd)) === '' &&
        allPassed(names, readFileSync(second, 'utf8'))
      ) {
        flaky.push(...names);
        why = '';
      }
    }
    say(
      `${step.name}: ${why === '' ? 'ok' : why} (${String(Math.round((Date.now() - t) / 1000))} s)`,
    );
    if (why !== '') {
      failed.push(step.name);
      const text = readFileSync(log, 'utf8');
      broken.push(...failedTests(text), ...hangingTests(text).map((t) => `${t} hangs`));
      process.stdout.write(`${text.split('\n').slice(-60).join('\n')}\n`);
    }
  }
  if (values.bless) {
    const pictures = 'rust/crates/captain-desktop/tests/screens/macos';
    // A diff leaves out files that git does not know yet: a new picture was missing (12/24).
    git('add', '--intent-to-add', '--', pictures);
    const patch = execFileSync('git', ['-C', dir, 'diff', '--binary', '--', pictures], {
      env,
      maxBuffer: 256 * 1024 * 1024,
    });
    git('reset', '--quiet');
    writeFileSync(join(report, 'baselines.patch'), patch);
    say(`look at the images, then git apply ${join(report, 'baselines.patch')} in your branch`);
  }
  const took = `${String(Math.round((Date.now() - started) / 60_000))} min, ${what.label}`;
  const names = tested.map((t) => `#${t.name}`).join(' ');
  const onto = batch
    ? `, merged onto main ${git('rev-parse', '--short', 'origin/main')}: ${names}`
    : '';
  const second = flaky.length === 0 ? '' : `, on the second try ${flaky.join(', ')},`;
  const red = failed.join(', ') + (broken.length === 0 ? '' : `: ${broken.join(', ')}`);
  if (failed.length === 0)
    status(tested, 'success', `passed on the Mac mini${second} in ${took}${onto}`);
  else if (batch) status(tested, 'pending', `check it alone: failed (${red})${onto}`);
  else status(tested, 'failure', `failed: ${red} (${took})`);
} catch (e) {
  failed = ['setup'];
  const why = e instanceof Error ? e.message : String(e);
  say(`error: ${why}`);
  const { state, description } = stopped(e);
  status(tested, state, description);
} finally {
  const [size, free] = [buildBytes(dir), freeBytes()];
  if (keepBuild(size, free)) say(`kept the build: ${gb(size)}, ${gb(free)} free`);
  else {
    dropBuild(dir);
    say(`deleted the build: ${gb(size)}, ${gb(free)} free before`);
  }
  await slot.release();
}
const all = tested.map((t) => t.name).join(' ');
say(
  failed.length === 0
    ? `PASS ${all}${flaky.length === 0 ? '' : `, flaky: ${flaky.join(', ')}`} (${report})`
    : `FAIL ${all}: ${failed.join(', ')} (${report})`,
);
process.exitCode = failed.length === 0 ? 0 : 1;

/** Run CI's `checks` again, which failed for want of this result. The slot is free by now. */
async function rerunGate({ name, sha }: Target): Promise<void> {
  for (let attempt = 0; attempt < 20; attempt++) {
    const action = gateAction(
      gh(`repos/${RELEASE_REPO}/commits/${sha}/check-runs?check_name=checks`),
    );
    if (action === 'none') return;
    if (action !== 'wait') {
      try {
        // Answers 201 with an empty object.
        gh('-X', 'POST', `repos/${RELEASE_REPO}/actions/jobs/${String(action.rerun)}/rerun`);
        say(`${name}: CI runs \`checks\` again`);
        return;
      } catch {
        // GitHub refuses while another job of the same run is still going.
        say(`${name}: CI cannot run \`checks\` again yet`);
      }
    }
    await new Promise((r) => setTimeout(r, 30_000));
  }
  say(`${name}: \`checks\` was not run again: re-run it on the PR`);
}
if (failed.length === 0 && !values.full && !values.bless && !values['no-status'])
  await Promise.all(tested.map(rerunGate));
