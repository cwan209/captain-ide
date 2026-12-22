// Real-machine smoke test (docs/TECH_DESIGN.md §17.9). Installs Captain from scratch beside the
// person's real one, then walks the critical user journeys with real Claude Code: in the desktop
// app's real window (a screenshot after every step), through `capi`, or both. An independent Claude
// then judges each step from the evidence alone. See test/smoke/README.md.
//
//   node test/smoke/run.ts [--desktop] [--cli] [--impl rust|ts] [--launchd] [--release <tag>] [--keep]
//                          [--report-issue]
//
// Runs in a §13 slot (test/runs/runs.ts, docs/proposals/V2-RUST.md §13): its own id, Captain home,
// web port and HOME under ~/.captain-runs, at most six at once. The daemon runs in the foreground
// (`capi daemon run`), killed at the end; only `--launchd` registers it with launchd, under a label
// that carries the run id, and that takes the launchd lock (one such run at a time).
//
// Exit code: 0 all steps passed and the verifier agreed, 1 otherwise, 2 bad usage or unsafe setup.
import { execFile, spawn, type ChildProcess } from 'node:child_process';
import { generateKeyPairSync, sign } from 'node:crypto';
import {
  copyFileSync,
  createWriteStream,
  existsSync,
  mkdirSync,
  readdirSync,
  readFileSync,
  writeFileSync,
} from 'node:fs';
import { homedir, userInfo } from 'node:os';
import { join, resolve } from 'node:path';
import { parseArgs, promisify } from 'node:util';
import { z } from 'zod';
import { sshsig } from '../../scripts/release/sshsig.ts';
import {
  acquireRun,
  collectGarbage,
  defaultRoot,
  claudeTokenEnv,
  forgetTrust,
  grantTrust,
  type Run,
} from '../runs/runs.ts';
import { runCliJourney } from './journey-cli.ts';
import { runDesktopJourney } from './journey-desktop.ts';
import { redSteps, sendResult, writeReport } from './report.ts';
import { Recorder } from './steps.ts';
import { disagreements, verify, type VerifyOutcome } from './verify.ts';

const REPO_ROOT = resolve(import.meta.dirname, '../..');
const run = promisify(execFile);

const { values } = parseArgs({
  options: {
    root: { type: 'string', default: defaultRoot() },
    release: { type: 'string' },
    // rust: the v2 single binary (build-rust.ts, `capi daemon run`); ts: the frozen v1 build.
    impl: { type: 'string', default: 'rust' },
    launchd: { type: 'boolean', default: false },
    'captain-model': { type: 'string', default: 'haiku' },
    'worker-model': { type: 'string', default: 'haiku' },
    'verifier-model': { type: 'string', default: 'haiku' },
    claude: { type: 'string', default: 'claude' },
    keep: { type: 'boolean', default: false },
    // Which journeys: the desktop app's (macOS), capi's, or with both flags one after the other on
    // the same install. Neither flag means the desktop app.
    cli: { type: 'boolean', default: false },
    desktop: { type: 'boolean', default: false },
    'no-verify': { type: 'boolean', default: false },
    'report-issue': { type: 'boolean', default: false },
  },
});

const log = (line: string) => process.stdout.write(`${line}\n`);
const die = (msg: string): never => {
  process.stderr.write(`smoke: ${msg}\n`);
  process.exit(2);
};

if (values.impl !== 'rust' && values.impl !== 'ts') die('--impl rust|ts');
const rust = values.impl === 'rust';
const tier = { desktop: values.desktop || !values.cli, cli: values.cli };
if (tier.desktop && (!rust || process.platform !== 'darwin'))
  die('the desktop app needs macOS and --impl rust; use --cli for the capi journeys alone');
const realHome = homedir();
const isMac = process.platform === 'darwin';
if (values.launchd && !isMac) die('--launchd needs macOS');

// Set once the run holds its slot (main()); everything below derives from it.
let slot: Run | undefined;
const R = (): Run => {
  if (slot === undefined) throw new Error('no run slot yet');
  return slot;
};

// Never touch the person's real Captain.
for (const real of ['.captain', '.captain-dev']) {
  const root = resolve(values.root);
  if (resolve(realHome, real) === root || root.startsWith(`${resolve(realHome, real)}/`))
    die(`refusing to use ${root}: that is a real Captain home`);
}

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
    HOME: R().fakeHome,
    PATH: [join(R().fakeHome, '.local', 'bin'), ...path].join(':'),
    ...extra,
  };
}

/**
 * The daemon's settings: with --launchd, install.sh hands them to `capi daemon install`, which keeps
 * them in the plist; otherwise the foreground daemon gets them directly.
 */
const daemonEnv = (): Record<string, string> => ({
  CAPTAIN_HOME: R().home,
  CAPTAIN_WORKSPACE: R().workspace,
  CAPTAIN_WEB_PORT: String(R().port),
  CAPTAIN_DEFAULT_MODEL: values['worker-model'],
  CAPTAIN_CAPTAIN_MODEL: values['captain-model'],
  CAPTAIN_GITHUB_WATCH: '0',
  // Debug logging is opt-in from the caller's shell (CAPTAIN_LOG_LEVEL=debug node test/smoke/run.ts …),
  // since cliEnv drops every other CAPTAIN_* setting of the person running the test.
  ...(process.env['CAPTAIN_LOG_LEVEL'] === undefined
    ? {}
    : { CAPTAIN_LOG_LEVEL: process.env['CAPTAIN_LOG_LEVEL'] }),
});

const ExecErrorSchema = z.object({ stdout: z.string().optional(), stderr: z.string().optional() });

/**
 * The Claude config the run's agents use: the run's own (foreground daemon with a token, see
 * test/runs) or, under launchd, whose plist keeps no token, the person's ~/.claude.json.
 */
const claudeJson = (): string => (values.launchd ? join(realHome, '.claude.json') : R().claudeJson);

const capiPath = (): string => join(R().fakeHome, '.local', 'bin', 'capi');
async function capi(args: readonly string[]): Promise<string> {
  try {
    const r = await run(capiPath(), [...args], { env: cliEnv(), timeout: 60_000 });
    // --json answers are parsed: stderr carries hints (the Rust capi's "next: …"), not data.
    return args.includes('--json') ? r.stdout : `${r.stdout}${r.stderr}`;
  } catch (e) {
    const err = ExecErrorSchema.safeParse(e);
    const out = err.success ? `${err.data.stderr ?? ''}${err.data.stdout ?? ''}` : '';
    throw new Error(`capi ${args.join(' ')} failed: ${out}${String(e)}`, { cause: e });
  }
}

/** The run's throwaway workspace repository (its home and dirs come from the slot). */
async function prepare(): Promise<void> {
  const workspace = R().workspace;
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
  // Captain works in this repo; a person would have accepted Claude's trust dialog for it.
  log(`smoke: ${grantTrust(workspace, claudeJson())}`);
}

/**
 * Build this checkout's tarball and sign it with a throwaway key, as the black-box install test
 * does: the raw `.sig` and, for v2's install.sh, the `.sshsig` envelope of the same key.
 */
async function buildTarball(): Promise<{ tarball: string; pubkey: string; out: string }> {
  const dir = join(R().side, 'build');
  mkdirSync(dir, { recursive: true });
  const script = rust ? 'scripts/release/build-rust.ts' : 'scripts/release/build.ts';
  // Captain.app takes a release GPUI build; only the desktop journey looks at it.
  const desktop = rust && !tier.desktop ? ['--no-desktop'] : [];
  const r = await run(process.execPath, [join(REPO_ROOT, script), '--out', dir, ...desktop], {
    cwd: REPO_ROOT,
    maxBuffer: 64 * 1024 * 1024,
  });
  const built = readdirSync(dir).find((f) => f.endsWith('.tar.gz'));
  if (built === undefined) throw new Error('build produced no tarball');
  const tarball = join(dir, 'captain.tar.gz');
  copyFileSync(join(dir, built), tarball);
  const { privateKey, publicKey } = generateKeyPairSync('ed25519');
  const bytes = readFileSync(tarball);
  writeFileSync(`${tarball}.sig`, sign(null, bytes, privateKey).toString('base64'));
  writeFileSync(`${tarball}.sshsig`, sshsig(privateKey, bytes));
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

/**
 * The run's daemon in the foreground (§13.2): the installed `capi daemon run` (v1: its captaind.mjs),
 * in its own process group so the run's release kills it and every agent it started. It keeps the
 * real HOME: Claude Code's subscription login does not work with a temporary one.
 */
function startDaemon(): ChildProcess {
  const cur = join(R().home, 'daemon', 'current');
  const out = createWriteStream(join(R().reportDir, 'daemon.log'), { flags: 'a' });
  const env = {
    ...cliEnv(daemonEnv()),
    HOME: realHome,
    CAPTAIN_CAP_PATH: join(cur, 'bin', 'capi'),
    // The run's own Claude config, so agents leave the person's ~/.claude.json alone.
    ...(R().env['CLAUDE_CONFIG_DIR'] === undefined
      ? {}
      : { CLAUDE_CONFIG_DIR: R().env['CLAUDE_CONFIG_DIR'] }),
    ...claudeTokenEnv(R()),
  };
  const child = rust
    ? spawn(join(cur, 'bin', 'capi'), ['daemon', 'run'], {
        env,
        detached: true,
        cwd: R().workspace,
      })
    : spawn(join(cur, 'node'), [join(cur, 'captaind.mjs'), 'run'], {
        env,
        detached: true,
        cwd: R().workspace,
      });
  child.stdout.pipe(out);
  child.stderr.pipe(out);
  if (child.pid !== undefined) R().ownProcess(child.pid);
  return child;
}

/** SIGTERM the daemon's process group and wait for it to exit (agents with it). */
function stopDaemon(child: ChildProcess): Promise<string> {
  if (child.exitCode !== null)
    return Promise.resolve(`daemon had exited (${String(child.exitCode)})`);
  return new Promise((res) => {
    const pid = child.pid ?? 0;
    const timer = setTimeout(() => {
      try {
        process.kill(-pid, 'SIGKILL');
      } catch {
        // gone
      }
      res('daemon did not stop within 15 s: killed');
    }, 15_000);
    child.once('exit', (code, signal) => {
      clearTimeout(timer);
      res(`daemon stopped (${signal ?? String(code)})`);
    });
    try {
      process.kill(-pid, 'SIGTERM');
    } catch {
      child.kill('SIGTERM');
    }
  });
}

async function main(): Promise<number> {
  const startedAt = Date.now();
  await collectGarbage(values.root, log);
  slot = await acquireRun({
    kind: tier.desktop ? 'smoke-desktop' : 'smoke-cli',
    root: values.root,
    // Opening a GUI window takes the Mac's desktop lock (test/runs): one windowed test at a time.
    exclusive: [
      ...(values.launchd ? (['launchd'] as const) : []),
      ...(tier.desktop ? (['desktop'] as const) : []),
    ],
    log,
  });
  const release = async () => {
    if (values.keep) return;
    await R().release();
  };
  for (const sig of ['SIGINT', 'SIGTERM'] as const)
    process.once(sig, () => {
      void release().finally(() => process.exit(130));
    });
  try {
    return await smoke(startedAt);
  } finally {
    await release();
  }
}

async function smoke(startedAt: number): Promise<number> {
  const { reportDir, home: captainHome, label } = R();
  await prepare();
  log(`smoke: run ${R().id}, report in ${reportDir}`);
  const rec = new Recorder(reportDir, log);
  const mode = `${values.release === undefined ? 'this checkout' : `release ${values.release}`}, ${rust ? 'Rust (v2)' : 'TS (v1)'}, daemon ${values.launchd ? 'under launchd' : 'in the foreground'}, ${[...(tier.desktop ? ['desktop app'] : []), ...(tier.cli ? ['capi'] : [])].join(' + ')}`;
  let daemon: ChildProcess | undefined;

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
      expect: values.launchd
        ? 'install.sh prints "signature OK", installs a build, registers and starts the daemon under launchd, prints the daemon status and "done", with no error.'
        : 'install.sh prints "signature OK", installs a build and prints "done", with no error. (The test then starts the installed daemon in the foreground; whether it answers is the next step.)',
    },
    values.release === undefined ? ['build'] : [],
    async (ctx) => {
      const installSh = join(R().side, 'install.sh');
      if (values.release === undefined) {
        copyFileSync(
          join(REPO_ROOT, rust ? 'scripts/install.sh' : 'scripts/install-ts.sh'),
          installSh,
        );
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
      const args = [installSh, '--workspace', R().workspace];
      if (!values.launchd) args.push('--no-launchd');
      const env = cliEnv(daemonEnv());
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
      if (!values.launchd) {
        daemon = startDaemon();
        ctx.note(
          `started \`${join(R().home, 'daemon', 'current', 'bin', 'capi')} daemon run\` in the foreground (pid ${String(daemon.pid ?? '?')})`,
        );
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

  const restartDaemon = async (): Promise<string> => {
    if (values.launchd) {
      await launchctl(['kickstart', '-k', `gui/${String(userInfo().uid)}/${label}`]);
      return `launchctl kickstart -k ${label}`;
    }
    const stopped = daemon === undefined ? 'no daemon was running' : await stopDaemon(daemon);
    daemon = startDaemon();
    return `${stopped}; started it again (pid ${String(daemon.pid ?? '?')})`;
  };
  // Under launchd a clean stop is the only one that lasts: launchd restarts a daemon that was killed.
  const stopForApp = async (): Promise<string> => {
    if (!values.launchd) return daemon === undefined ? 'no daemon was running' : stopDaemon(daemon);
    const said = await capi(['daemon', 'stop']);
    // It answers before the daemon has let go of its agents and exited.
    for (let i = 0; i < 40; i++) {
      if (
        !(await capi(['status']).then(
          () => true,
          () => false,
        ))
      )
        break;
      await new Promise((r) => setTimeout(r, 500));
    }
    return `$ capi daemon stop\n${said}`;
  };
  if (tier.desktop) {
    await runDesktopJourney(rec, {
      fakeHome: R().fakeHome,
      captainHome,
      socketDir: R().side,
      env: cliEnv(daemonEnv()),
      restartDaemon,
      stopDaemon: stopForApp,
      launchd: values.launchd,
      capi,
      ownProcess: (pid) => {
        R().ownProcess(pid);
      },
      log,
    });
  }
  // After the desktop journey, which wants an empty Captain for its first screenshot.
  if (tier.cli) await runCliJourney(rec, { capi, workerModel: values['worker-model'] });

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
          // A foreground daemon is the test's own: stop it the way launchd would, then uninstall.
          if (daemon !== undefined) ctx.note(await stopDaemon(daemon));
          // launchd's daemon logs into its home, which the uninstall deletes.
          for (const log of values.launchd ? ['captaind.out.log', 'captaind.err.log'] : []) {
            const from = join(captainHome, 'logs', log);
            if (existsSync(from)) copyFileSync(from, join(reportDir, log));
          }
          ctx.note(await capi(['uninstall', '--purge', '--yes']));
        } finally {
          await launchctl(['bootout', `gui/${String(userInfo().uid)}/${label}`]);
          // Agents killed with the daemon still write their session stats to ~/.claude.json on the
          // way out, which can re-add an entry; sweep again once they have had time to exit.
          ctx.note(forgetTrust(R().side));
          ctx.note(forgetTrust(captainHome));
          await new Promise((r) => setTimeout(r, 10_000));
          ctx.note(forgetTrust(R().side));
          ctx.note(forgetTrust(captainHome));
        }
      },
    );
  } else {
    log(
      `smoke: --keep: run ${R().id} keeps its slot files; the daemon ${values.launchd ? `(${label})` : `(pid ${String(daemon?.pid ?? '?')})`} still runs; capi is ${capiPath()}`,
    );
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
      env: {
        ...(R().env['CLAUDE_CONFIG_DIR'] === undefined
          ? {}
          : { CLAUDE_CONFIG_DIR: R().env['CLAUDE_CONFIG_DIR'] }),
        ...claudeTokenEnv(R()),
      },
    });
  }
  const disputed = verdict.verdicts === null ? [] : disagreements(rec.results, verdict.verdicts);
  const ok =
    !rec.failed() &&
    !rec.results.some((r) => r.status === 'skip' && r.pending !== true) &&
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
    await run('osascript', [
      '-e',
      `display notification "${redSteps(rec.results)}" with title "Captain smoke test failed"`,
    ]).catch((e: unknown) => {
      log(`smoke: no notification: ${String(e)}`);
    });
  }
  if (values['report-issue'])
    // A result that does not arrive is reported in the morning as a night without one.
    await sendResult({ ok, reportDir, markdown: md, summary: redSteps(rec.results) }).catch(
      (e: unknown) => log(`smoke: could not send the result to GitHub: ${String(e)}`),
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
