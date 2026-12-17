import { execFileSync } from 'node:child_process';
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { connect, type Socket } from 'node:net';
import { join, resolve } from 'node:path';
import {
  FrameDecoder,
  PROTOCOL_VERSION,
  TerminalFrameDecoder,
  encodeFrame,
  type Credential,
  type TerminalFrame,
} from '@captain/protocol';
import { loadConfig, type DaemonConfig } from '../src/config.ts';
import { startDaemon, type Daemon, type StartOptions } from '../src/lifecycle/startup.ts';
import { createLogger } from '../src/log.ts';

export const FIXTURES = resolve(import.meta.dirname, 'fixtures');
export const FAKE_CLAUDE = join(FIXTURES, 'fake-claude.sh');
// Stand-in for the installed capi CLI (lives with the cli package; referenced by path only).
export const CAP = resolve(import.meta.dirname, '../../cli/test/fixtures/cap.ts');

// Run from a git hook (lefthook's pre-push), git exports GIT_DIR and friends. A scratch repo's
// `git init`/`commit` would then write into the repository being pushed: a commit "initial" that
// deletes every file landed on a real branch that way. Every test that imports this file is safe.
for (const key of Object.keys(process.env)) {
  if (key.startsWith('GIT_')) Reflect.deleteProperty(process.env, key);
}

/** Short tmp paths: Unix socket paths are capped at ~104 bytes. */
export function tmpHome(): string {
  return mkdtempSync('/tmp/cpt-');
}

/** A scratch repository with one commit on main: where task worktrees are cut from. */
export function tmpRepo(): string {
  const repo = mkdtempSync('/tmp/cpt-ws-');
  const env = {
    ...process.env,
    GIT_AUTHOR_NAME: 't',
    GIT_AUTHOR_EMAIL: 't@example.com',
    GIT_COMMITTER_NAME: 't',
    GIT_COMMITTER_EMAIL: 't@example.com',
  };
  const g = (...args: string[]) => execFileSync('git', args, { cwd: repo, env, stdio: 'pipe' });
  g('init', '-q', '-b', 'main');
  writeFileSync(join(repo, 'README.md'), '# scratch\n');
  g('add', '-A');
  g('commit', '-q', '-m', 'initial');
  return repo;
}

export function testConfig(home: string, extra: NodeJS.ProcessEnv = {}): DaemonConfig {
  // Runs work in a scratch dir unless a test names one.
  return loadConfig({
    CAPTAIN_HOME: home,
    CAPTAIN_CAP_PATH: CAP,
    CAPTAIN_CLAUDE_PATH: FAKE_CLAUDE,
    CAPTAIN_TEST: '1',
    ...extra,
  });
}

export const quietLog = createLogger({ level: 'error', write: () => undefined });

export async function startTest(
  home = tmpHome(),
  opts: Partial<StartOptions> & { workspace?: string } = {},
): Promise<{ daemon: Daemon; config: DaemonConfig; home: string; cleanup(): Promise<void> }> {
  const config = testConfig(home, { CAPTAIN_WORKSPACE: opts.workspace ?? '/tmp' });
  const outcome = await startDaemon(config, {
    log: quietLog,
    // The test's own HOME: trust writes for a tree's worktrees must never reach the real ~/.claude.json.
    hostEnv: { ...process.env, HOME: home, ...opts.hostEnv },
    runs: { trust: () => Promise.resolve('trusted'), graceMs: 300, probeDelayMs: 50, ...opts.runs },
    ownerCheckMs: 100,
    ...(opts.clock === undefined ? {} : { clock: opts.clock }),
  });
  if (!outcome.started) throw new Error('daemon did not start');
  return {
    daemon: outcome.daemon,
    config,
    home,
    cleanup: async () => {
      await outcome.daemon.shutdown('test');
      rmSync(home, { recursive: true, force: true });
    },
  };
}

export function userCredential(config: DaemonConfig): Credential {
  return { kind: 'user', key: readFileSync(config.userKeyPath, 'utf8').trim() };
}

export interface Client {
  welcome: Record<string, unknown>;
  /** Frames that are not responses (evt, lagged). */
  onFrame(fn: (f: Record<string, unknown>) => void): void;
  send(frame: unknown): void;
  call(
    method: string,
    params?: unknown,
    opts?: Record<string, unknown>,
  ): Promise<Record<string, unknown>>;
  close(): void;
}

function open(path: string): Promise<Socket> {
  return new Promise((res, rej) => {
    const s = connect(path);
    s.once('connect', () => {
      res(s);
    });
    s.once('error', rej);
  });
}

export async function controlClient(
  config: DaemonConfig,
  credential?: Credential,
  protocol = PROTOCOL_VERSION,
): Promise<Client> {
  const sock = await open(config.socketPath);
  const dec = new FrameDecoder();
  const waiting: ((f: Record<string, unknown>) => void)[] = [];
  const byId = new Map<number, (f: Record<string, unknown>) => void>();
  const others: ((f: Record<string, unknown>) => void)[] = [];
  sock.on('data', (chunk: Buffer) => {
    for (const f of dec.push(chunk) as Record<string, unknown>[]) {
      const id = f['id'];
      if (f['t'] === 'res' && typeof id === 'number') byId.get(id)?.(f);
      else if (waiting.length > 0) waiting.shift()?.(f);
      else for (const o of others) o(f);
    }
  });
  const first = new Promise<Record<string, unknown>>((r) => waiting.push(r));
  sock.write(
    encodeFrame({
      t: 'hello',
      protocol,
      buildHash: 'dev',
      client: { kind: 'cli', version: 'test' },
      ...(credential === undefined ? {} : { credential }),
      mode: 'control',
    }),
  );
  const welcome = await first;
  let next = 1;
  return {
    welcome,
    onFrame: (fn) => others.push(fn),
    send: (frame) => sock.write(encodeFrame(frame)),
    call: (method, params = {}, opts) =>
      new Promise((r) => {
        const id = next++;
        byId.set(id, r);
        sock.write(
          encodeFrame({ t: 'req', id, method, params, ...(opts === undefined ? {} : { opts }) }),
        );
      }),
    close: () => sock.destroy(),
  };
}

export interface TermClient {
  frames: TerminalFrame[];
  next(type: TerminalFrame['type'], timeoutMs?: number): Promise<TerminalFrame>;
  send(bytes: Uint8Array): void;
  close(): void;
}

export async function terminalClient(
  config: DaemonConfig,
  runId: string,
  cols = 100,
  rows = 30,
): Promise<TermClient> {
  const sock = await open(config.socketPath);
  const json = new FrameDecoder();
  let term: TerminalFrameDecoder | null = null;
  const frames: TerminalFrame[] = [];
  const listeners: (() => void)[] = [];
  sock.on('data', (chunk: Buffer) => {
    if (term === null) {
      json.feed(chunk);
      const welcome = json.next();
      if (welcome === undefined) return;
      term = new TerminalFrameDecoder();
      chunk = Buffer.from(json.takeRest());
    }
    frames.push(...term.push(chunk));
    for (const l of listeners.splice(0)) l();
  });
  sock.write(
    encodeFrame({
      t: 'hello',
      protocol: PROTOCOL_VERSION,
      buildHash: 'dev',
      client: { kind: 'desktop', version: 'test' },
      credential: userCredential(config),
      mode: 'terminal',
    }),
  );
  sock.write(encodeFrame({ t: 'attach', runId, cols, rows }));
  let seen = 0;
  return {
    frames,
    next: (type, timeoutMs = 5000) =>
      new Promise((res, rej) => {
        const deadline = setTimeout(() => {
          rej(new Error(`no ${type} frame`));
        }, timeoutMs);
        const check = () => {
          while (seen < frames.length) {
            const f = frames[seen++];
            if (f?.type === type) {
              clearTimeout(deadline);
              res(f);
              return;
            }
          }
          listeners.push(check);
        };
        check();
      }),
    send: (b) => sock.write(b),
    close: () => sock.destroy(),
  };
}

export async function until<T>(
  fn: () => T | undefined | false | Promise<T | undefined | false>,
  timeoutMs = 5000,
  what = 'condition',
): Promise<T> {
  const end = Date.now() + timeoutMs;
  for (;;) {
    const v = await fn();
    if (v !== undefined && v !== false) return v;
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await new Promise((r) => setTimeout(r, 25));
  }
}
