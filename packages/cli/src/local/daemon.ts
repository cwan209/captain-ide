import { execFile } from 'node:child_process';
import { existsSync } from 'node:fs';
import { mkdir, readFile, rm, writeFile } from 'node:fs/promises';
import { homedir, userInfo } from 'node:os';
import { basename, dirname, join, resolve } from 'node:path';
import { promisify } from 'node:util';
import { connect } from 'node:net';
import { FrameDecoder, PROTOCOL_VERSION, encodeFrame } from '@captain/protocol';
import { captainHome } from '../env.ts';

const execFileAsync = promisify(execFile);
const sleep = (ms: number) =>
  new Promise<void>((r) => {
    setTimeout(r, ms);
  });

export const LAUNCHD_LABEL = 'dev.captain.daemon';

export interface PlistInput {
  label: string;
  nodePath: string;
  entry: string;
  home: string;
  logsDir: string;
  /** PATH for the daemon and every agent it starts: launchd's default lacks claude, git from brew… */
  path: string;
  extraEnv?: Readonly<Record<string, string>>;
}

const xml = (s: string) =>
  s
    .replaceAll('&', '&amp;')
    .replaceAll('<', '&lt;')
    .replaceAll('>', '&gt;')
    .replaceAll('"', '&quot;');

/**
 * User LaunchAgent (§7.1): starts at login, restarted after a crash but not after a clean exit
 * (KeepAlive.SuccessfulExit=false), throttled to one start per 5 s, not App-Napped.
 */
export function buildPlist(p: PlistInput): string {
  const env: Record<string, string> = { CAPTAIN_HOME: p.home, PATH: p.path, ...p.extraEnv };
  const envXml = Object.entries(env)
    .map(([k, v]) => `      <key>${xml(k)}</key>\n      <string>${xml(v)}</string>`)
    .join('\n');
  return `<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
  <dict>
    <key>Label</key>
    <string>${xml(p.label)}</string>
    <key>ProgramArguments</key>
    <array>
      <string>${xml(p.nodePath)}</string>
      <string>${xml(p.entry)}</string>
      <string>run</string>
    </array>
    <key>EnvironmentVariables</key>
    <dict>
${envXml}
    </dict>
    <key>RunAtLoad</key>
    <true/>
    <key>KeepAlive</key>
    <dict>
      <key>SuccessfulExit</key>
      <false/>
    </dict>
    <key>ThrottleInterval</key>
    <integer>5</integer>
    <key>ProcessType</key>
    <string>Interactive</string>
    <key>StandardOutPath</key>
    <string>${xml(join(p.logsDir, 'captaind.out.log'))}</string>
    <key>StandardErrorPath</key>
    <string>${xml(join(p.logsDir, 'captaind.err.log'))}</string>
  </dict>
</plist>
`;
}

/** What `capi daemon …` needs to know; computed the same way the daemon computes it (config.ts). */
export interface DaemonPaths {
  home: string;
  socketPath: string;
  logsDir: string;
  /** captaind entry script the LaunchAgent runs. */
  entry: string;
  buildHash: string;
}

export function daemonPaths(env: NodeJS.ProcessEnv = process.env): DaemonPaths {
  const home = resolve(captainHome(env));
  return {
    home,
    socketPath: join(home, 'captaind.sock'),
    logsDir: join(home, 'logs'),
    entry: env['CAPTAIN_DAEMON_ENTRY'] ?? repoDaemonEntry(import.meta.dirname),
    buildHash: env['CAPTAIN_BUILD_HASH'] ?? 'dev',
  };
}

/**
 * captaind's entry in the repo layout, until the installed layout (§4.9) exists. `here` is
 * packages/cli/src/local when run from source but packages/cli/dist in the bundled `capi`, so walk
 * up to the directory that holds packages/daemon instead of counting levels.
 */
export function repoDaemonEntry(here: string): string {
  const rel = join('packages', 'daemon', 'src', 'main.ts');
  for (let dir = here; ; dir = dirname(dir)) {
    if (existsSync(join(dir, rel))) return join(dir, rel);
    if (dirname(dir) === dir) return resolve(here, '../../../daemon/src/main.ts');
  }
}

/** The dev daemon (~/.captain-dev) gets its own label so it runs beside the real one. */
export function labelFor(home: string): string {
  const name = basename(home);
  return name === '.captain'
    ? LAUNCHD_LABEL
    : `${LAUNCHD_LABEL}.${name.replace(/^\./, '').replaceAll(/[^\w-]/g, '-')}`;
}

export function plistPath(label: string): string {
  return join(homedir(), 'Library', 'LaunchAgents', `${label}.plist`);
}

/** Is a daemon answering on `path`? Any welcome or reject to a hello means yes. */
export function probeDaemon(path: string, timeoutMs = 1000): Promise<boolean> {
  return new Promise((resolvePromise) => {
    const sock = connect(path);
    const dec = new FrameDecoder();
    const done = (alive: boolean) => {
      clearTimeout(timer);
      sock.destroy();
      resolvePromise(alive);
    };
    const timer = setTimeout(() => {
      done(false);
    }, timeoutMs);
    sock.once('error', () => {
      done(false);
    });
    sock.once('connect', () => {
      sock.write(
        encodeFrame({
          t: 'hello',
          protocol: PROTOCOL_VERSION,
          buildHash: 'probe',
          client: { kind: 'cli', version: 'probe' },
          mode: 'control',
        }),
      );
    });
    sock.on('data', (chunk: Buffer) => {
      try {
        if (dec.push(chunk).length > 0) done(true);
      } catch {
        done(true);
      }
    });
  });
}

async function launchctl(args: string[]): Promise<{ ok: boolean; out: string }> {
  try {
    const { stdout, stderr } = await execFileAsync('launchctl', args);
    return { ok: true, out: `${stdout}${stderr}` };
  } catch (err) {
    const e = err as { stdout?: string; stderr?: string; message: string };
    return { ok: false, out: `${e.stdout ?? ''}${e.stderr ?? e.message}` };
  }
}

/**
 * Variables the installed daemon needs from the installer (§7.8): its build hash, the `capi` agents
 * call (the installed shim, not a checkout's) and the workspace. Also the daemon settings that
 * config.json (§15) will own once it exists: web port, models and the GitHub watch, so an install
 * beside the real one (the smoke test, a second home) keeps them across launchd restarts. Only
 * those set are written.
 */
const PLIST_ENV_KEYS = [
  'CAPTAIN_BUILD_HASH',
  'CAPTAIN_CAP_PATH',
  'CAPTAIN_WORKSPACE',
  'CAPTAIN_WEB_PORT',
  'CAPTAIN_DEFAULT_MODEL',
  'CAPTAIN_CAPTAIN_MODEL',
  'CAPTAIN_GITHUB_WATCH',
] as const;

const KEPT_PLIST_KEYS = PLIST_ENV_KEYS.filter(
  (k) => k !== 'CAPTAIN_BUILD_HASH' && k !== 'CAPTAIN_CAP_PATH',
);

export function plistExtraEnv(env: NodeJS.ProcessEnv): Record<string, string> {
  const out: Record<string, string> = {};
  for (const key of PLIST_ENV_KEYS) {
    const v = env[key];
    if (v !== undefined && v !== '' && !(key === 'CAPTAIN_BUILD_HASH' && v === 'dev')) out[key] = v;
  }
  return out;
}

const unxml = (s: string) =>
  s
    .replaceAll('&quot;', '"')
    .replaceAll('&gt;', '>')
    .replaceAll('&lt;', '<')
    .replaceAll('&amp;', '&');

/** One EnvironmentVariables value from a plist buildPlist wrote, or undefined. */
export function plistEnvValue(plist: string, key: string): string | undefined {
  const m = new RegExp(`<key>${key}</key>\\s*<string>([^<]*)</string>`).exec(plist);
  return m?.[1] === undefined ? undefined : unxml(m[1]);
}

/** ProgramArguments of a plist buildPlist wrote: [node, entry, 'run']. */
export function plistProgram(plist: string): string[] {
  const m = /<key>ProgramArguments<\/key>\s*<array>([\s\S]*?)<\/array>/.exec(plist);
  if (!m?.[1]) return [];
  return [...m[1].matchAll(/<string>([^<]*)<\/string>/g)].map((x) => unxml(x[1] ?? ''));
}

export const DAEMON_USAGE = 'capi daemon install | uninstall | start | stop | restart | status';

/**
 * `capi daemon <cmd>`: manage the user LaunchAgent (§7.1). Works without a running daemon by design
 * (§9.3). Exit codes follow errors.ts: 0 ok, 2 usage, 6 daemon not running.
 */
export async function runDaemonCommand(
  argv: readonly string[],
  out: (line: string) => void = (l) => process.stdout.write(`${l}\n`),
): Promise<number> {
  const [cmd] = argv;
  const p = daemonPaths();
  if (cmd === 'status') {
    const alive = await probeDaemon(p.socketPath);
    out(
      alive ? `captaind is running (${p.socketPath})` : `captaind is not running (${p.socketPath})`,
    );
    return alive ? 0 : 6;
  }
  if (process.platform !== 'darwin') {
    out(`capi daemon ${cmd ?? ''} manages a launchd LaunchAgent and only works on macOS.`);
    out(`Run the daemon in the foreground instead: node ${p.entry}`);
    return 2;
  }
  const label = labelFor(p.home);
  const domain = `gui/${String(userInfo().uid)}`;
  const plist = plistPath(label);
  switch (cmd) {
    case 'install': {
      await mkdir(join(homedir(), 'Library', 'LaunchAgents'), { recursive: true });
      await mkdir(p.logsDir, { recursive: true, mode: 0o700 });
      // Re-running install.sh or self-update without --workspace keeps the workspace (and the
      // other daemon settings) set before. Build hash and capi path always come from this install.
      const extraEnv = plistExtraEnv(process.env);
      const before = await readFile(plist, 'utf8').catch(() => '');
      for (const key of KEPT_PLIST_KEYS) {
        if (extraEnv[key] !== undefined) continue;
        const old = plistEnvValue(before, key);
        if (old !== undefined) extraEnv[key] = old;
      }
      const content = buildPlist({
        label,
        nodePath: process.execPath,
        entry: p.entry,
        home: p.home,
        logsDir: p.logsDir,
        // launchd's default PATH lacks claude, Homebrew git…; agents inherit this one.
        path: process.env['PATH'] ?? '/usr/bin:/bin',
        extraEnv,
      });
      await writeFile(plist, content, { mode: 0o644 });
      // Re-installing replaces a loaded agent; "not loaded" from bootout is expected. bootout
      // returns before the old job is gone, and bootstrap meanwhile fails with "5: Input/output
      // error" (seen on every quick re-install on the Mac mini), so wait for it, then retry.
      await launchctl(['bootout', `${domain}/${label}`]);
      for (let i = 0; i < 50 && (await launchctl(['print', `${domain}/${label}`])).ok; i++) {
        await sleep(100);
      }
      let r = await launchctl(['bootstrap', domain, plist]);
      for (let i = 0; i < 5 && !r.ok; i++) {
        await sleep(500);
        r = await launchctl(['bootstrap', domain, plist]);
      }
      out(
        r.ok
          ? `installed ${plist} and started ${label}`
          : `launchctl bootstrap failed: ${r.out.trim()}`,
      );
      return r.ok ? 0 : 1;
    }
    case 'uninstall': {
      await launchctl(['bootout', `${domain}/${label}`]);
      // bootout returns while the daemon is still shutting down (stopping agents, writing
      // captain-resume.json). Callers delete its home next, so wait until the job is gone.
      for (let i = 0; i < 150 && (await launchctl(['print', `${domain}/${label}`])).ok; i++) {
        await sleep(100);
      }
      await rm(plist, { force: true });
      out(`removed ${label}`);
      return 0;
    }
    case 'start':
    case 'restart': {
      const r = await launchctl([
        'kickstart',
        ...(cmd === 'restart' ? ['-k'] : []),
        `${domain}/${label}`,
      ]);
      out(r.ok ? `${cmd === 'start' ? 'started' : 'restarted'} ${label}` : r.out.trim());
      return r.ok ? 0 : 1;
    }
    case 'stop': {
      // SIGTERM → clean exit 0 → KeepAlive leaves it stopped until the next start or login.
      const r = await launchctl(['kill', 'SIGTERM', `${domain}/${label}`]);
      out(r.ok ? `stopped ${label}` : r.out.trim());
      return r.ok ? 0 : 1;
    }
    case undefined:
    default:
      out(`usage: ${DAEMON_USAGE}`);
      return 2;
  }
}
