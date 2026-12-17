import { execFile, spawn as spawnChild, type ChildProcess } from 'node:child_process';
import { createWriteStream, type WriteStream } from 'node:fs';
import { chmod, mkdir, rm, stat, writeFile } from 'node:fs/promises';
import { dirname, join } from 'node:path';
import { promisify } from 'node:util';
import type { LaunchPlan, ScreenProbe, SendAction } from '@captain/adapters';
import type { RunId } from '@captain/protocol';
import { spawn as spawnPty, type IPty } from 'node-pty';
import { errorFields, type Logger } from '../../log.ts';
import { deliverToInbox } from './inbox.ts';
import {
  collectTree,
  killRecorded,
  parsePs,
  signalGroup,
  writeProcRecord,
  type ProcRecord,
  type ProcRow,
} from './procTree.ts';
import { DEFAULT_KEYFRAME_EVERY_MS, KeyframeRecorder, keyframeDirOf } from './keyframes.ts';
import { DEFAULT_SCROLLBACK, Screen, type Snapshot } from './screen.ts';
import { ensureSpawnHelper, nodePtyDir } from './spawnHelper.ts';
import type { TrustState } from './trust.ts';

const execFileAsync = promisify(execFile);

/** Every process with its start time. Lives here because the Supervisor is the only spawner. */
export async function listProcesses(): Promise<ProcRow[]> {
  const { stdout } = await execFileAsync('ps', ['-A', '-o', 'pid=,ppid=,pgid=,lstart='], {
    maxBuffer: 16 * 1024 * 1024,
  });
  return parsePs(stdout);
}

export interface TerminalSink {
  output(data: string): void;
  ended(info: ExitInfo): void;
}

export interface ExitInfo {
  exitCode: number | null;
  signal: number | null;
  /** We asked it to stop (stop()), so the run is `killed`, not `exited`. */
  stoppedByUs: boolean;
}

export interface SupervisorHooks {
  /** A parsed stdout line of a headless run (stream-json). */
  streamLine(runId: RunId, data: unknown): void;
  /** New output reached the screen; the service decides whether to probe it. */
  screenChanged(runId: RunId): void;
  exited(runId: RunId, info: ExitInfo): void;
}

export interface SupervisorOptions {
  runsDir: string;
  log: Logger;
  hooks: SupervisorHooks;
  /** Claude workspace trust (trust.ts). Injected for tests. */
  trust: (dir: string) => Promise<TrustState>;
  /**
   * Record trust for a directory Captain created itself; false when it is not Captain's own or the
   * write was refused. Everything else stays blocked for the person to decide.
   */
  grantTrust?: (dir: string) => Promise<boolean>;
  /** Stop: wait for a graceful exit, then SIGTERM, then SIGKILL (§6.2). */
  graceMs?: number;
  procRefreshMs?: number;
  initialSize?: { cols: number; rows: number };
  /** How long a pty send waits for the input prompt to appear (default 1500 ms). */
  promptWaitMs?: number;
  /** Replay keyframe interval per live run (§5.3, default 5 min); 0 turns keyframes off. */
  keyframeEveryMs?: number;
}

export type StartResult =
  | { ok: true; pid: number; pidStart: string }
  | { ok: false; reason: 'workspace_trust'; path: string };

export type DeliverResult = 'delivered' | 'not_at_prompt' | 'failed';

interface Managed {
  runId: RunId;
  plan: LaunchPlan;
  pid: number;
  pty?: IPty;
  child?: ChildProcess;
  screen: Screen;
  log: WriteStream;
  keyframes: KeyframeRecorder;
  sinks: Set<TerminalSink>;
  /** The size each attached client asked for; the pty takes the smallest (tmux's default). */
  sizes: Map<TerminalSink, { cols: number; rows: number }>;
  stopping: boolean;
  exited: Promise<ExitInfo>;
  /** Resolves after cleanup and hooks.exited ran: the state the service records is final. */
  finished?: Promise<ExitInfo>;
  procTimer: NodeJS.Timeout;
  takenOver: boolean;
  lastRecord?: ProcRecord;
  /** Refreshes can overlap (timer and stop); a slow older one must not overwrite a newer record. */
  recordSeq: number;
  recordApplied: number;
  /**
   * proc.json writes, one at a time: two overlapping refreshes renamed the same tmp file and the
   * second hit ENOENT, and a refresh still in flight at exit wrote the file back after it was
   * removed (#182).
   */
  recordWrite: Promise<void>;
}

/**
 * The only code in the daemon that touches agent processes (§4.4). Owns the pty (or pipes), the
 * headless screen, the raw log and the process-tree record. Knows nothing about tasks or the DB.
 */
export class Supervisor {
  private readonly runs = new Map<RunId, Managed>();
  /** sessionRef → run: one live process per session, the only lock Claude has (spike §4). */
  private readonly sessions = new Map<string, RunId>();
  private spawnHelperChecked = false;
  private readonly opts: Required<Omit<SupervisorOptions, 'initialSize'>> & {
    initialSize: { cols: number; rows: number };
  };

  constructor(opts: SupervisorOptions) {
    this.opts = {
      graceMs: 5000,
      procRefreshMs: 30_000,
      promptWaitMs: 1500,
      keyframeEveryMs: DEFAULT_KEYFRAME_EVERY_MS,
      grantTrust: () => Promise.resolve(false),
      initialSize: { cols: 120, rows: 40 },
      ...opts,
    };
  }

  /** Once per daemon, before the first pty: see spawnHelper.ts. */
  private checkSpawnHelper(): void {
    if (this.spawnHelperChecked) return;
    this.spawnHelperChecked = true;
    try {
      const r = ensureSpawnHelper(nodePtyDir());
      if (r.state === 'fixed') this.opts.log.info('made node-pty spawn-helper executable', r);
      if (r.state === 'missing' || r.state === 'unfixable') {
        this.opts.log.error('node-pty spawn-helper is not usable; pty runs will fail', r);
      }
    } catch (err) {
      this.opts.log.warn('could not check node-pty spawn-helper', errorFields(err));
    }
  }

  get runsDir(): string {
    return this.opts.runsDir;
  }

  runDir(runId: RunId): string {
    return join(this.opts.runsDir, runId);
  }

  /**
   * Whether Claude's trust dialog would block a run in `dir` (the start precondition, checked
   * ahead): untrusted, and not a directory Captain may trust itself.
   */
  /** Claude's recorded trust for `dir`, without writing anything. */
  trustState(dir: string): Promise<TrustState> {
    return this.opts.trust(dir);
  }

  async trustBlocked(dir: string): Promise<boolean> {
    if ((await this.opts.trust(dir)) !== 'untrusted') return false;
    return !(await this.opts.grantTrust(dir)) || (await this.opts.trust(dir)) === 'untrusted';
  }

  async start(runId: RunId, plan: LaunchPlan): Promise<StartResult> {
    if (this.runs.has(runId)) throw new Error(`run ${runId} already has a process`);
    const holder = this.sessions.get(plan.sessionRef);
    if (holder !== undefined) {
      throw new Error(
        `session ${plan.sessionRef} is held by live run ${holder}; one process per session`,
      );
    }
    // workspace_trust is the only precondition kind; a new kind fails typechecking here first.
    for (const pre of plan.preconditions) {
      // Only a definite "untrusted" blocks; "unknown" spawns and the screen probe catches the dialog.
      if (await this.trustBlocked(pre.path)) return { ok: false, reason: pre.kind, path: pre.path };
    }

    const dir = this.runDir(runId);
    await mkdir(dir, { recursive: true, mode: 0o700 });
    for (const f of plan.setupFiles) {
      await mkdir(dirname(f.path), { recursive: true, mode: 0o700 });
      await writeFile(f.path, f.content, { mode: f.mode ?? 0o600 });
      await chmod(f.path, f.mode ?? 0o600);
    }
    if (plan.inboxPath !== undefined) await rm(plan.inboxPath, { force: true });

    const { cols, rows } = this.opts.initialSize;
    const logPath = join(dir, 'output.log');
    // The log is opened for append: keyframe offsets must count what an earlier process left there.
    const base = await stat(logPath).then(
      (st) => st.size,
      () => 0,
    );
    const screen = new Screen(cols, rows, DEFAULT_SCROLLBACK, base);
    const log = createWriteStream(logPath, { flags: 'a', mode: 0o600 });
    const keyframes = new KeyframeRecorder({
      dir: keyframeDirOf(logPath),
      everyMs: this.opts.keyframeEveryMs,
      take: () => screen.keyframe(),
      log: this.opts.log.child({ runId }),
      since: base,
    });
    const sinks = new Set<TerminalSink>();

    let pty: IPty | undefined;
    let child: ChildProcess | undefined;
    let resolveExit: (info: ExitInfo) => void = () => undefined;
    const exited = new Promise<ExitInfo>((r) => {
      resolveExit = r;
    });

    const onOutput = (data: string) => {
      log.write(data);
      screen.write(data);
      for (const s of sinks) s.output(data);
      this.opts.hooks.screenChanged(runId);
    };

    let pid: number;
    if (plan.kind === 'pty') {
      this.checkSpawnHelper();
      // node-pty makes the child a session and group leader, so -pid reaches its whole group.
      pty = spawnPty(plan.file, [...plan.args], {
        name: 'xterm-256color',
        cols,
        rows,
        cwd: plan.cwd,
        env: { ...plan.env },
      });
      pid = pty.pid;
      pty.onData(onOutput);
      pty.onExit(({ exitCode, signal }) => {
        resolveExit({ exitCode, signal: signal ?? null, stoppedByUs: false });
      });
    } else {
      child = spawnChild(plan.file, [...plan.args], {
        cwd: plan.cwd,
        env: { ...plan.env },
        detached: true,
        stdio: ['pipe', 'pipe', 'pipe'],
      });
      if (child.pid === undefined) {
        const err = await new Promise<Error>((r) => child?.once('error', r));
        log.end();
        screen.dispose();
        throw err;
      }
      pid = child.pid;
      let partial = '';
      child.stdout?.setEncoding('utf8');
      child.stdout?.on('data', (chunk: string) => {
        onOutput(chunk.replaceAll('\n', '\r\n'));
        partial += chunk;
        const lines = partial.split('\n');
        partial = lines.pop() ?? '';
        for (const line of lines) {
          if (line.trim() === '') continue;
          try {
            this.opts.hooks.streamLine(runId, JSON.parse(line) as unknown);
          } catch {
            /* not JSON: already in the log */
          }
        }
      });
      child.stderr?.setEncoding('utf8');
      child.stderr?.on('data', (chunk: string) => {
        onOutput(chunk.replaceAll('\n', '\r\n'));
      });
      child.stdin?.on('error', () => undefined);
      child.on('exit', (code, sig) => {
        resolveExit({ exitCode: code, signal: sig === null ? null : 1, stoppedByUs: false });
      });
      for (const line of plan.stdinLines ?? []) child.stdin?.write(`${JSON.stringify(line)}\n`);
    }

    const m: Managed = {
      runId,
      plan,
      pid,
      ...(pty === undefined ? {} : { pty }),
      ...(child === undefined ? {} : { child }),
      screen,
      log,
      keyframes,
      sinks,
      sizes: new Map(),
      stopping: false,
      exited,
      procTimer: setInterval(() => {
        void this.refreshProcRecord(m);
      }, this.opts.procRefreshMs),
      takenOver: false,
      recordSeq: 0,
      recordApplied: 0,
      recordWrite: Promise.resolve(),
    };
    m.procTimer.unref();
    keyframes.start();
    this.runs.set(runId, m);
    this.sessions.set(plan.sessionRef, runId);
    void this.refreshProcRecord(m);

    m.finished = exited.then(async (info) => {
      const final = { ...info, stoppedByUs: m.stopping };
      clearInterval(m.procTimer);
      // Leftover children of a finished agent (dev servers, watchers) are leaks (§7.3).
      signalGroup(m.pid, 'SIGTERM');
      if (m.lastRecord !== undefined) {
        void killRecorded(
          m.lastRecord.tree.filter((p) => p.pid !== m.pid),
          { graceMs: this.opts.graceMs, list: listProcesses },
        );
      }
      await screen.flush();
      await keyframes.stop(this.opts.keyframeEveryMs > 0);
      this.runs.delete(runId);
      this.sessions.delete(plan.sessionRef);
      for (const s of sinks) s.ended(final);
      sinks.clear();
      log.end();
      await m.recordWrite;
      await rm(join(dir, 'proc.json'), { force: true });
      this.opts.hooks.exited(runId, final);
      return final;
    });

    // The start time is what tells this process apart from a later one with the same pid (§7.3).
    const pidStart =
      (await listProcesses().catch(() => [])).find((p) => p.pid === pid)?.start ?? 'unknown';
    return { ok: true, pid, pidStart };
  }

  private async refreshProcRecord(m: Managed): Promise<void> {
    const seq = ++m.recordSeq;
    try {
      const rows = await listProcesses();
      const tree = collectTree(rows, m.pid, m.pid);
      const root = tree.find((p) => p.pid === m.pid);
      if (root === undefined || !this.runs.has(m.runId) || seq < m.recordApplied) return;
      m.recordApplied = seq;
      m.lastRecord = {
        runId: m.runId,
        root: { pid: root.pid, start: root.start },
        pgid: m.pid,
        tree: tree.map((p) => ({ pid: p.pid, start: p.start })),
        updatedAt: new Date().toISOString(),
      };
      const rec = m.lastRecord;
      const write = m.recordWrite.then(async () => {
        // The run ended while this waited: its proc.json is being removed, not refreshed.
        if (!this.runs.has(m.runId)) return;
        await writeProcRecord(join(this.runDir(m.runId), 'proc.json'), rec);
      });
      m.recordWrite = write.catch(() => undefined);
      await write;
    } catch (err) {
      this.opts.log.warn('proc record refresh failed', { runId: m.runId, ...errorFields(err) });
    }
  }

  has(runId: RunId): boolean {
    return this.runs.has(runId);
  }

  active(): RunId[] {
    return [...this.runs.keys()];
  }

  probe(runId: RunId): ScreenProbe | null {
    return this.runs.get(runId)?.screen.probe() ?? null;
  }

  /**
   * The screen once everything received so far is parsed. The terminal parses output a moment
   * after it arrives, so a probe right then can miss what just came: a trust dialog printed just
   * before a pending probe fired was never seen, and nothing printed after it (CI, #179).
   */
  async probeParsed(runId: RunId): Promise<ScreenProbe | null> {
    const m = this.runs.get(runId);
    if (m === undefined) return null;
    await m.screen.flush();
    return this.runs.get(runId) === m ? m.screen.probe() : null;
  }

  text(runId: RunId, lines: number): { text: string; cols: number; rows: number } | null {
    const m = this.runs.get(runId);
    if (m === undefined) return null;
    return { text: m.screen.text(lines), ...m.screen.size };
  }

  /**
   * Deliver one SendAction. pty bytes go in only when `atPrompt` says the screen is an empty input
   * prompt: a keystroke in a permission or trust dialog can approve something (§6.2).
   */
  async deliver(
    runId: RunId,
    action: SendAction,
    atPrompt: (s: ScreenProbe) => boolean,
  ): Promise<DeliverResult> {
    const m = this.runs.get(runId);
    if (m === undefined) return 'failed';
    switch (action.via) {
      case 'socket':
        try {
          await deliverToInbox(action.path, action.frame);
          return 'delivered';
        } catch (err) {
          this.opts.log.warn('inbox delivery failed', { runId, ...errorFields(err) });
          return 'failed';
        }
      case 'stdin': {
        const stdin = m.child?.stdin;
        if (stdin === undefined || stdin === null || stdin.destroyed) return 'failed';
        stdin.write(`${JSON.stringify(action.line)}\n`);
        return 'delivered';
      }
      case 'pty': {
        if (m.pty === undefined) return 'failed';
        // The Stop hook can land before the TUI has redrawn its prompt, so a send right after a
        // turn ends waits briefly for the prompt instead of giving up at once.
        const deadline = Date.now() + this.opts.promptWaitMs;
        for (;;) {
          await m.screen.flush();
          if (atPrompt(m.screen.probe())) break;
          if (Date.now() >= deadline || this.runs.get(runId) !== m) return 'not_at_prompt';
          await new Promise((r) => setTimeout(r, 50));
        }
        m.pty.write(action.bytes);
        return 'delivered';
      }
    }
  }

  /** Keystrokes from a client that has taken the run over. Ignored otherwise. */
  input(runId: RunId, data: string): boolean {
    const m = this.runs.get(runId);
    if (m?.pty === undefined || !m.takenOver) return false;
    m.pty.write(data);
    return true;
  }

  setTakenOver(runId: RunId, on: boolean): void {
    const m = this.runs.get(runId);
    if (m !== undefined) m.takenOver = on;
  }

  /**
   * With `client`, that attached client's size counts and the pty takes the smallest of all of
   * them, so a narrow pane (the TUI's middle column) and a wide browser tab can watch one run
   * without one squeezing the other's view mid-line. Without it, the size is applied as is.
   */
  resize(runId: RunId, cols: number, rows: number, client?: TerminalSink): void {
    const m = this.runs.get(runId);
    if (m === undefined) return;
    if (client !== undefined && m.sinks.has(client)) m.sizes.set(client, { cols, rows });
    this.applySize(m, client === undefined ? { cols, rows } : null);
  }

  private applySize(m: Managed, exact: { cols: number; rows: number } | null): void {
    let want = exact;
    if (want === null) {
      for (const s of m.sizes.values())
        want =
          want === null
            ? { ...s }
            : { cols: Math.min(want.cols, s.cols), rows: Math.min(want.rows, s.rows) };
    }
    if (want === null) return;
    const cur = m.screen.size;
    if (cur.cols === want.cols && cur.rows === want.rows) return;
    m.pty?.resize(want.cols, want.rows);
    m.screen.resize(want.cols, want.rows);
  }

  /** Snapshot, then live output (§7.4). The pending part is output the snapshot does not include yet. */
  attach(
    runId: RunId,
    sink: TerminalSink,
  ): { snapshot: Snapshot; pending: string; detach(): void } | null {
    const m = this.runs.get(runId);
    if (m === undefined) return null;
    const { snapshot, pending } = m.screen.snapshot();
    m.sinks.add(sink);
    return {
      snapshot,
      pending,
      detach: () => {
        m.sinks.delete(sink);
        // The smallest client left: the others get their room back.
        if (m.sizes.delete(sink)) this.applySize(m, null);
      },
    };
  }

  /**
   * Graceful exit actions first (adapter.exit), then SIGTERM to the group, then SIGKILL, then every
   * recorded descendant (§6.2). Resolves when the process has exited.
   */
  async stop(
    runId: RunId,
    opts: {
      force?: boolean;
      exitActions?: readonly SendAction[];
      atPrompt?: (s: ScreenProbe) => boolean;
    } = {},
  ): Promise<ExitInfo | null> {
    const m = this.runs.get(runId);
    if (m === undefined) return null;
    m.stopping = true;
    // Children that left the group are only found through the record; take a fresh one now, since
    // the timer refreshes every 30 s and an exit action may end the root before we look again.
    await this.refreshProcRecord(m);
    const grace = this.opts.graceMs;
    const waitExit = (ms: number) =>
      Promise.race([
        m.exited.then(() => true),
        new Promise<boolean>((r) =>
          setTimeout(() => {
            r(false);
          }, ms),
        ),
      ]);

    if (opts.force !== true) {
      for (const action of opts.exitActions ?? []) {
        await this.deliver(runId, action, opts.atPrompt ?? (() => false));
      }
      if (m.child !== undefined) m.child.stdin?.end();
      if ((opts.exitActions?.length ?? 0) > 0 || m.child !== undefined) await waitExit(grace);
    }
    if (this.runs.has(runId)) {
      // Again: the exit actions may have taken long enough for new children to appear (§7.3).
      await this.refreshProcRecord(m);
      signalGroup(m.pid, 'SIGTERM');
      if (!(await waitExit(grace))) {
        signalGroup(m.pid, 'SIGKILL');
        m.pty?.kill('SIGKILL');
        m.child?.kill('SIGKILL');
      }
    }
    return (await m.finished) ?? { ...(await m.exited), stoppedByUs: true };
  }

  /** Daemon shutdown: every run goes (its pty master closes with us anyway, §7.5). */
  async stopAll(): Promise<void> {
    await Promise.all(this.active().map((id) => this.stop(id, { force: true })));
  }
}
