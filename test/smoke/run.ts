// Real-machine smoke test (docs/TECH_DESIGN.md §17.9). Installs Captain from scratch beside the
// person's real one, then walks the critical user journeys in `capi tui` (a real pty) with real
// Claude Code, a screenshot after every step, a light check of the browser version, and an
// independent Claude that judges each step from the screenshots alone. See test/smoke/README.md.
//
//   node test/smoke/run.ts [--cli] [--release <tag>] [--keep] [--headed] [--video] [--report-issue]
//
// Exit code: 0 all steps passed and the verifier agreed, 1 otherwise, 2 bad usage or unsafe setup.
import { execFile, spawn, type ChildProcess } from 'node:child_process';
import { generateKeyPairSync, sign } from 'node:crypto';
import {
  copyFileSync,
  existsSync,
  mkdirSync,
  readdirSync,
  readFileSync,
  renameSync,
  rmSync,
  writeFileSync,
} from 'node:fs';
import { homedir, userInfo } from 'node:os';
import { join, resolve } from 'node:path';
import { parseArgs, promisify } from 'node:util';
import { chromium, type Page } from '@playwright/test';
import { z } from 'zod';
import { ptyProcess } from '../blackbox/pty.ts';
import { runWebCheck } from './journey.ts';
import { runTuiJourney } from './journey-tui.ts';
import { runCliJourney } from './journey-cli.ts';
import { reportIssue, writeReport } from './report.ts';
import { Recorder } from './steps.ts';
import { showTerminal } from './termshot.ts';
import { disagreements, verify, type VerifyOutcome } from './verify.ts';

const REPO_ROOT = resolve(import.meta.dirname, '../..');
const run = promisify(execFile);

const { values } = parseArgs({
  options: {
    root: { type: 'string', default: join(homedir(), '.captain-smoke') },
    release: { type: 'string' },
    port: { type: 'string', default: '4891' },
    'captain-model': { type: 'string', default: 'haiku' },
    'worker-model': { type: 'string', default: 'haiku' },
    'verifier-model': { type: 'string', default: 'haiku' },
    claude: { type: 'string', default: 'claude' },
    keep: { type: 'boolean', default: false },
    headed: { type: 'boolean', default: false },
    cli: { type: 'boolean', default: false },
    video: { type: 'boolean', default: false },
    'no-verify': { type: 'boolean', default: false },
    'report-issue': { type: 'boolean', default: false },
  },
});

const log = (line: string) => process.stdout.write(`${line}\n`);
const die = (msg: string): never => {
  process.stderr.write(`smoke: ${msg}\n`);
  process.exit(2);
};

// One fixed root, wiped at the start of every run: run directories and the inbox socket path must
// stay under macOS's 104-byte limit, and a fixed CAPTAIN_HOME name gives a fixed launchd label
// (dev.captain.daemon.captain-smoke) that a crashed earlier run can be cleaned up by.
const root = resolve(values.root);
const realHome = homedir();
const fakeHome = join(root, 'home');
const captainHome = join(root, 'captain-smoke');
const workspace = join(root, 'workspace');
const stamp = new Date().toISOString().replaceAll(/[:.]/g, '-');
const reportDir = join(root, 'reports', stamp);
const label = 'dev.captain.daemon.captain-smoke';
const isMac = process.platform === 'darwin';

// Never touch the person's real Captain.
for (const real of ['.captain', '.captain-dev']) {
  if (
    resolve(realHome, real) === captainHome ||
    captainHome.startsWith(`${resolve(realHome, real)}/`)
  )
    die(`refusing to use ${captainHome}: that is a real Captain home`);
}
if (`${captainHome}/runs/r_${'0'.repeat(32)}/inbox.sock`.length > 103)
  die(`--root ${root} is too long for the agents' socket paths; pick a shorter one`);

async function launchctl(args: readonly string[]): Promise<void> {
  if (!isMac) return;
  await run('launchctl', [...args]).catch(() => undefined);
}

/**
 * Sub-process env for the installed CLI, as a person who just installed it would have it: the temp
 * HOME with its ~/.local/bin first on PATH, so its capi wins over the person's own, and none of
 * the person's CAPTAIN_* settings.
 */
function cliEnv(extra: Record<string, string> = {}): NodeJS.ProcessEnv {
  const env: NodeJS.ProcessEnv = {};
  for (const [k, v] of Object.entries(process.env))
    if (!k.startsWith('CAPTAIN_') && v !== undefined) env[k] = v;
  // The real ~/.local/bin stays (Claude Code's own installer puts `claude` there), just behind ours.
  const path = (process.env['PATH'] ?? '/usr/bin:/bin').split(':').filter((d) => d !== '');
  return {
    ...env,
    HOME: fakeHome,
    PATH: [join(fakeHome, '.local', 'bin'), ...path].join(':'),
    ...extra,
  };
}

/** The daemon's settings; install.sh hands them to `capi daemon install`, which keeps them in the plist. */
const daemonEnv = {
  CAPTAIN_HOME: captainHome,
  CAPTAIN_WORKSPACE: workspace,
  CAPTAIN_WEB_PORT: values.port,
  CAPTAIN_DEFAULT_MODEL: values['worker-model'],
  CAPTAIN_CAPTAIN_MODEL: values['captain-model'],
  CAPTAIN_GITHUB_WATCH: '0',
};

const ExecErrorSchema = z.object({ stdout: z.string().optional(), stderr: z.string().optional() });

const capiPath = join(fakeHome, '.local', 'bin', 'capi');
async function capi(args: readonly string[]): Promise<string> {
  try {
    const r = await run(capiPath, [...args], { env: cliEnv(), timeout: 60_000 });
    return `${r.stdout}${r.stderr}`;
  } catch (e) {
    const err = ExecErrorSchema.safeParse(e);
    const out = err.success ? `${err.data.stderr ?? ''}${err.data.stdout ?? ''}` : '';
    throw new Error(`capi ${args.join(' ')} failed: ${out}${String(e)}`, { cause: e });
  }
}

/** A clean slate: the previous run's daemon gone, its files gone, reports kept. */
async function prepare(): Promise<void> {
  await launchctl(['bootout', `gui/${String(userInfo().uid)}/${label}`]);
  for (const d of ['home', 'captain-smoke', 'workspace', 'build'])
    rmSync(join(root, d), { recursive: true, force: true });
  mkdirSync(reportDir, { recursive: true });
  mkdirSync(fakeHome, { recursive: true });
  mkdirSync(workspace, { recursive: true });
  const git = (...a: string[]) => run('git', a, { cwd: workspace });
  await git('init', '-q', '-b', 'main');
  writeFileSync(
    join(workspace, 'README.md'),
    '# Smoke test repo\n\nA throwaway repository for the Captain smoke test.\n',
  );
  await git('add', '.');
  await git(
    '-c',
    'user.name=Captain Smoke',
    '-c',
    'user.email=smoke@localhost',
    'commit',
    '-qm',
    'init',
  );
}

/** Build this checkout's tarball and sign it with a throwaway key, as the black-box install test does. */
async function buildTarball(): Promise<{ tarball: string; pubkey: string; out: string }> {
  const dir = join(root, 'build');
  mkdirSync(dir, { recursive: true });
  const r = await run(
    process.execPath,
    [join(REPO_ROOT, 'scripts/release/build.ts'), '--out', dir],
    {
      cwd: REPO_ROOT,
      maxBuffer: 64 * 1024 * 1024,
    },
  );
  const built = readdirSync(dir).find((f) => f.endsWith('.tar.gz'));
  if (built === undefined) throw new Error('build produced no tarball');
  const tarball = join(dir, 'captain.tar.gz');
  copyFileSync(join(dir, built), tarball);
  const { privateKey, publicKey } = generateKeyPairSync('ed25519');
  writeFileSync(`${tarball}.sig`, sign(null, readFileSync(tarball), privateKey).toString('base64'));
  const pubkey = publicKey.export({ type: 'spki', format: 'der' }).toString('base64');
  return { tarball, pubkey, out: `${r.stdout}${r.stderr}`.trim() || `built ${built}` };
}

function sh(cmd: string, args: readonly string[], env: NodeJS.ProcessEnv): Promise<string> {
  return new Promise((res, rej) => {
    const child = spawn(cmd, [...args], { env, stdio: ['ignore', 'pipe', 'pipe'] });
    let out = '';
    child.stdout.on('data', (d: Buffer) => (out += d.toString()));
    child.stderr.on('data', (d: Buffer) => (out += d.toString()));
    child.on('error', rej);
    child.on('close', (code) => {
      if (code === 0) res(out);
      else rej(new Error(`${cmd} exited ${String(code)}\n${out}`));
    });
  });
}

/** Remove the Claude trust entries the daemon wrote for the smoke worktrees (§8.2) from ~/.claude.json. */
function forgetTrust(): string {
  const file = join(realHome, '.claude.json');
  if (!existsSync(file)) return 'no ~/.claude.json';
  const parsed = z
    .object({ projects: z.record(z.string(), z.unknown()).optional() })
    .loose()
    .safeParse(JSON.parse(readFileSync(file, 'utf8')));
  if (!parsed.success || parsed.data.projects === undefined) return 'no projects in ~/.claude.json';
  const gone = Object.keys(parsed.data.projects).filter(
    (p) => p === root || p.startsWith(`${root}/`),
  );
  if (gone.length === 0) return 'no smoke entries in ~/.claude.json';
  const projects = Object.fromEntries(
    Object.entries(parsed.data.projects).filter(([p]) => !gone.includes(p)),
  );
  const tmp = `${file}.captain-smoke.${String(process.pid)}`;
  writeFileSync(tmp, JSON.stringify({ ...parsed.data, projects }, null, 2), { mode: 0o600 });
  renameSync(tmp, file);
  return `removed ${gone.length} smoke entries from ~/.claude.json`;
}

/**
 * The full tier (TECH_DESIGN §9.5): the journeys in `capi tui` in a real pty, a screenshot of the
 * terminal after each step, then a light check of the browser version.
 */
async function fullJourney(rec: Recorder): Promise<void> {
  const executablePath = process.env['PW_CHROMIUM_PATH'];
  const browser = await chromium.launch({
    headless: !values.headed,
    ...(executablePath === undefined ? {} : { executablePath }),
  });
  try {
    // The TUI's screenshots: its screen drawn into a page sized to 160×45 cells.
    const shots = await browser.newContext({ viewport: { width: 1300, height: 860 } });
    const shotPage = await shots.newPage();
    const { sc, parentId } = await runTuiJourney(rec, {
      capi,
      workerModel: values['worker-model'],
      startTui: () =>
        ptyProcess(capiPath, ['tui'], {
          cwd: workspace,
          env: cliEnv({ TERM: 'xterm-256color', LANG: 'en_US.UTF-8' }),
          size: { cols: 160, rows: 45 },
        }),
      showTui: (tui) => {
        rec.attachPage(
          tui === undefined ? undefined : shotPage,
          tui === undefined ? undefined : () => showTerminal(shotPage, tui.term),
        );
      },
    });
    await shots.close();

    let loginUrl = '';
    if (rec.passed('daemon-up'))
      loginUrl = (await capi(['open', '--print']).catch(() => '')).trim();
    const viewport = { width: 1440, height: 900 };
    let context = await browser.newContext({
      viewport,
      ...(values.video ? { recordVideo: { dir: reportDir, size: viewport } } : {}),
    });
    let page: Page;
    try {
      page = await context.newPage();
    } catch (e) {
      // Recording needs Playwright's own ffmpeg build, which may not be downloaded; the test itself
      // does not, so carry on without a video rather than fail every step.
      if (!values.video) throw e;
      log(`smoke: no video (${e instanceof Error ? e.message.split('\n')[0] : String(e)})`);
      await context.close();
      context = await browser.newContext({ viewport });
      page = await context.newPage();
    }
    rec.attachPage(page);
    try {
      await runWebCheck(rec, { capi, page }, loginUrl, { id: parentId, title: sc.parentTitle });
    } finally {
      rec.attachPage(undefined);
      await context.close();
    }
  } finally {
    await browser.close();
  }
}

async function main(): Promise<number> {
  const startedAt = Date.now();
  await prepare();
  log(`smoke: report in ${reportDir}`);
  const rec = new Recorder(reportDir, log);
  const mode = `${values.release === undefined ? 'this checkout' : `release ${values.release}`}, ${values.cli ? 'CLI only (quick tier)' : 'TUI + light web check (full tier)'}`;
  let linuxDaemon: ChildProcess | undefined;

  let tarball: { tarball: string; pubkey: string } | undefined;
  if (values.release === undefined) {
    await rec.step(
      {
        id: 'build',
        journey: 'Install from scratch',
        title: 'Build and sign the install tarball from this checkout (throwaway signing key)',
        expect: 'The build finishes and names a captain-<hash>-<os>-<arch>.tar.gz.',
      },
      [],
      async (ctx) => {
        const b = await buildTarball();
        tarball = b;
        ctx.note(b.out);
      },
    );
  }

  await rec.step(
    {
      id: 'install',
      journey: 'Install from scratch',
      title: `Run install.sh (${mode}) into an empty HOME and Captain home`,
      expect:
        'install.sh prints "signature OK", installs a build, registers and starts the daemon (on macOS), prints the daemon status and "done", with no error.',
    },
    values.release === undefined ? ['build'] : [],
    async (ctx) => {
      const installSh = join(root, 'install.sh');
      if (values.release === undefined) {
        copyFileSync(join(REPO_ROOT, 'scripts/install.sh'), installSh);
      } else {
        await sh(
          'curl',
          [
            '-fsSL',
            '-o',
            installSh,
            `https://github.com/cwan209/captain-ide/releases/download/${values.release}/install.sh`,
          ],
          process.env,
        );
      }
      const args = [installSh, '--workspace', workspace];
      const env = cliEnv(daemonEnv);
      if (tarball !== undefined) {
        args.push('--from', tarball.tarball);
        Object.assign(env, {
          CAPTAIN_INSTALL_TEST: '1',
          CAPTAIN_INSTALL_TEST_NODE: process.execPath,
          CAPTAIN_INSTALL_TEST_PUBKEY: tarball.pubkey,
        });
      } else if (values.release !== undefined) {
        args.push('--version', values.release);
      }
      const out = await sh('sh', args, env);
      ctx.note(out);
      if (!out.includes('signature OK')) throw new Error('no "signature OK" in the install output');
      if (!isMac) {
        // Linux has no launchd: start the installed daemon in the foreground (debugging only).
        const cur = join(captainHome, 'daemon', 'current');
        linuxDaemon = spawn(join(cur, 'node'), [join(cur, 'captaind.mjs'), 'run'], {
          env: { ...cliEnv(daemonEnv), HOME: realHome, CAPTAIN_CAP_PATH: join(cur, 'bin', 'capi') },
          stdio: 'ignore',
        });
      }
    },
  );

  await rec.step(
    {
      id: 'daemon-up',
      journey: 'Install from scratch',
      title: '`capi status` and `capi doctor` against the new install',
      expect:
        '`capi status` shows a running daemon; `capi doctor` reports its checks (warnings about the temporary HOME are fine, a failing daemon, pty or claude check is not).',
    },
    ['install'],
    async (ctx) => {
      let status = '';
      for (let i = 0; i < 40; i++) {
        try {
          status = await capi(['status']);
          break;
        } catch (e) {
          if (i === 39) throw e;
          await new Promise((r) => setTimeout(r, 500));
        }
      }
      ctx.note(`$ capi status\n${status}`);
      // A doctor problem on a fresh install is a real failure: it is what a person sees first.
      try {
        ctx.note(`$ capi doctor\n${await capi(['doctor'])}`);
      } catch (e) {
        ctx.note(`$ capi doctor\n${String(e)}`);
        throw e;
      }
    },
  );

  if (values.cli) {
    await runCliJourney(rec, { capi, workerModel: values['worker-model'] });
  } else {
    await fullJourney(rec);
  }

  // Cost of the whole run as Captain itself accounts it.
  let cost = '';
  if (rec.passed('daemon-up')) {
    cost = await capi(['captain', 'status']).catch((e: unknown) => String(e));
    cost += `\n${await capi(['task', 'tree']).catch((e: unknown) => String(e))}`;
  }

  if (!values.keep) {
    await rec.step(
      {
        id: 'uninstall',
        journey: 'Uninstall',
        title: '`capi uninstall --purge --yes` removes the smoke install',
        expect:
          'The uninstall output lists what it removed (launchd agent, shim, data) and ends without an error.',
      },
      ['install'],
      async (ctx) => {
        try {
          ctx.note(await capi(['uninstall', '--purge', '--yes']));
        } finally {
          await launchctl(['bootout', `gui/${String(userInfo().uid)}/${label}`]);
          linuxDaemon?.kill('SIGTERM');
          // Agents killed with the daemon still write their session stats to ~/.claude.json on the
          // way out, which can re-add an entry; sweep again once they have had time to exit.
          ctx.note(forgetTrust());
          await new Promise((r) => setTimeout(r, 10_000));
          ctx.note(forgetTrust());
        }
      },
    );
  } else {
    log(`smoke: --keep: ${label} still runs; capi is ${capiPath}`);
  }
  rec.write();

  let verdict: VerifyOutcome = { verdicts: null, error: 'skipped (--no-verify)' };
  const verifyStarted = Date.now();
  if (!values['no-verify']) {
    log('smoke: asking an independent Claude to check every step from its screenshot');
    verdict = await verify(reportDir, rec.results, {
      claude: values.claude,
      model: values['verifier-model'],
      timeoutMs: 10 * 60_000,
    });
  }
  const disputed = verdict.verdicts === null ? [] : disagreements(rec.results, verdict.verdicts);
  const ok =
    !rec.failed() &&
    !rec.results.some((r) => r.status === 'skip') &&
    (values['no-verify'] || (verdict.verdicts !== null && disputed.length === 0));
  const md = writeReport(reportDir, {
    ok,
    mode,
    steps: rec.results,
    verdict,
    disputed,
    cost,
    verifierMs: Date.now() - verifyStarted,
    totalMs: Date.now() - startedAt,
  });
  log(md);
  if (!ok && isMac) {
    // The issue is opened with the person's own gh login, and GitHub does not notify you of your
    // own issues, so say it on the Mac too.
    await run('osascript', [
      '-e',
      `display notification "${
        rec.results
          .filter((r) => r.status !== 'pass')
          .map((r) => r.id)
          .join(', ') || 'verifier disagreed'
      }" with title "Captain smoke test failed"`,
    ]).catch(() => undefined);
  }
  if (values['report-issue'])
    await reportIssue({ ok, reportDir, markdown: md }).catch((e: unknown) =>
      log(`smoke: could not report the issue: ${String(e)}`),
    );
  return ok ? 0 : 1;
}

main().then(
  (code) => process.exit(code),
  (e: unknown) => {
    process.stderr.write(`smoke: ${e instanceof Error ? (e.stack ?? e.message) : String(e)}\n`);
    process.exit(1);
  },
);
