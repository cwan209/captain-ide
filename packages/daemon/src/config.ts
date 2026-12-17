import { DEFAULT_AGENT_LIMITS, type AgentLimitValues } from './server/limits.ts';
import { DEFAULT_ALLOWED_DOMAINS } from '@captain/adapters';
import type { SchedulerConfig } from './domains/scheduler/index.ts';
import { existsSync } from 'node:fs';
import { homedir } from 'node:os';
import { basename, dirname, join, resolve } from 'node:path';

/** Where everything lives. Dev daemons use ~/.captain-dev so they never touch real data (§7.1). */
export interface DaemonConfig {
  home: string;
  socketPath: string;
  runsDir: string;
  /** Worktrees Captain creates (M2); only these get Claude trust written for them. */
  worktreesDir: string;
  /** Copies of files Captain changes outside its home, taken before each write. */
  backupsDir: string;
  spoolDir: string;
  logsDir: string;
  userKeyPath: string;
  epochPath: string;
  buildHash: string;
  /** `capi` that agents and hooks call: the copy installed with this daemon (§7.7). */
  capPath: string;
  /** Agent executable for the Claude adapter (default `claude` on the agent's PATH). */
  claudePath: string | undefined;
  /**
   * The agent sandbox (§22.2). On by default; CAPTAIN_SANDBOX=0 turns it off (debugging only).
   * CAPTAIN_SANDBOX_DOMAINS adds comma-separated hosts to the Bash network allow-list.
   */
  sandbox: { userHome: string; allowedDomains: readonly string[] } | undefined;
  /**
   * Browser shell (§9.4): loopback port, or null when off. CAPTAIN_WEB_PORT sets it (`off` turns it
   * off; 0 picks a free port, for tests). Default 4797 for ~/.captain, 4798 for any other home so
   * a dev daemon runs beside the real one. Off by default in test mode.
   */
  webPort: number | null;
  /** Built browser UI. CAPTAIN_UI_DIR, else `ui/` next to the installed daemon, else the checkout's build. */
  uiDir: string;
  /** CAPTAIN_TEST=1: test-only methods and short timeouts. */
  test: boolean;
  dbPath: string;
  /** The one directory runs work in (§15: one workspace per daemon). Worktrees per task come in M2. */
  workspace: string;
  defaultModel: string;
  /** Captain's model (§11); a resumed Captain keeps the model of its session. */
  captainModel: string;
  /** Test mode only: the black-box harness's fake agent replaces claude. */
  fakeAgent: string | undefined;
  /**
   * How long a permission waits for a decision in Captain (§8.2); afterwards only the terminal
   * dialog can answer it.
   */
  approvalWaitMs: number;
  /** What agents may start and create (§10.4); config.json (§15) will set these. */
  agentLimits: AgentLimitValues;
  /** This many crashes inside windowMs → safe mode (§7.5). */
  crashLoop: { count: number; windowMs: number };
  /** Source events to one run are merged for this long, and a run is woken at most this often (§14.5). */
  coalesceMs: number;
  wakeMinIntervalMs: number;
  /** A handler that shows no sign of work this long hands the event to its leader (§14.4). */
  escalateMs: number;
  /** Add gh-mine and the global PR subscription on first start (see githubWatch below). */
  githubWatch: boolean;
  /** Remind Captain to checkpoint this often, or once its context is this full (§11). */
  checkpointEveryMs: number;
  checkpointAtCtxPct: number;
  /** Questions Captain put to the person close unanswered after this long (`CAPTAIN_ASK_TTL_H`). */
  captainAskTtlMs: number;
  /** How often Captain's timers look (checkpoint nudge, ask expiry); tests shrink it. */
  captainTickMs: number;
  /** The person's plan comments wait this long for more before going out as one message (tests shrink it). */
  commentBatchMs?: number;
  /**
   * Auto-dispatch of ready subtasks (§13). CAPTAIN_SCHEDULER=0 is manual mode; off by default in
   * test mode (CAPTAIN_SCHEDULER=1 turns it on there). CAPTAIN_MAX_WORKERS caps live worker runs.
   */
  scheduler: SchedulerConfig;
  /**
   * task.verify (§13): the verifier's model (CAPTAIN_VERIFIER_MODEL, default haiku), whether an
   * agent setting verify starts it (CAPTAIN_AUTO_VERIFY; on, off in test mode unless =1), and the
   * time each verify command may take (CAPTAIN_VERIFY_TIMEOUT_S, default 600).
   */
  verify: { model: string; auto: boolean; commandTimeoutMs: number };
  /**
   * Run plan.check on every plan Captain submits (#109 follow-up). CAPTAIN_PLAN_CHECK_ON_SUBMIT=0
   * turns it off; off in test mode unless =1.
   */
  planCheckOnSubmit: boolean;
  /**
   * Remind a subtask's worker that ends its turn without handing over, then tell its leader
   * (#183). CAPTAIN_WORKER_HANDOVER=0 turns it off; off in test mode unless =1.
   */
  workerHandover: boolean;
  /**
   * A tree that passed verification is pushed and opened as a PR (#105). CAPTAIN_AUTO_PR=0 turns
   * it off; off in test mode unless =1. config.json `git.pullRequest` picks draft or ready.
   */
  autoPr: boolean;
  /**
   * Daily online DB backup (§5.7) into backupsDir. CAPTAIN_DB_BACKUP=0 turns the schedule off (off
   * in test mode unless =1; `capi db backup` works either way). CAPTAIN_DB_BACKUP_KEEP daily copies
   * are kept (default 7); CAPTAIN_DB_BACKUP_EVERY_MIN is the age that makes a new one due (default
   * 1440, a day). The first check runs startDelayMs after the daemon is ready.
   */
  dbBackup: { enabled: boolean; keep: number; intervalMs: number; startDelayMs: number };
  /**
   * Terminal replay (§5.3): a live run's screen is saved as a keyframe this often.
   * CAPTAIN_KEYFRAME_EVERY_MIN (fractions allowed, so tests use 0.01 for 600 ms; `off` = 0) wins
   * over config.json `terminal.keyframeEveryMin`; null means not set here, so config.json or the
   * default of 5 minutes decides (keyframeEveryMsFrom).
   */
  terminal: { keyframeEveryMs: number | null };
}

/**
 * The CLI was `cap` until 12/15. A LaunchAgent written before the rename still names `…/bin/cap`,
 * which no longer exists, and every hook would then fail with exit 127 (so turns never end in the
 * dock). Follow the rename when the old file is gone and the new one sits next to it.
 */
export function capPathFrom(
  fromEnv: string | undefined,
  repoBin: string,
  exists: (p: string) => boolean = existsSync,
): string {
  if (fromEnv === undefined || fromEnv === '') return repoBin;
  if (basename(fromEnv) === 'cap' && !exists(fromEnv)) {
    const renamed = join(dirname(fromEnv), 'capi');
    if (exists(renamed)) return renamed;
  }
  return fromEnv;
}

/**
 * `gh-mine` lists every open PR of the machine's gh login, and gh's login is per machine (keychain),
 * not per CAPTAIN_HOME: a test home on the Mac mini filled its Needs you with Luke's real PRs (#182).
 * So only the default home watches by default; any other home needs CAPTAIN_GITHUB_WATCH=1.
 */
export function githubWatch(env: NodeJS.ProcessEnv, home: string): boolean {
  if (env['CAPTAIN_TEST'] === '1') return false;
  const flag = env['CAPTAIN_GITHUB_WATCH'];
  if (flag === '0') return false;
  if (flag === '1') return true;
  return home === resolve(join(homedir(), '.captain'));
}

export function loadConfig(env: NodeJS.ProcessEnv = process.env): DaemonConfig {
  const home = resolve(
    env['CAPTAIN_HOME'] ??
      join(homedir(), env['CAPTAIN_DEV'] === '1' ? '.captain-dev' : '.captain'),
  );
  const repoBin = resolve(import.meta.dirname, '../../cli/bin/capi');
  return {
    home,
    socketPath: join(home, 'captaind.sock'),
    runsDir: join(home, 'runs'),
    worktreesDir: join(home, 'worktrees'),
    backupsDir: join(home, 'backups'),
    spoolDir: join(home, 'spool'),
    logsDir: join(home, 'logs'),
    userKeyPath: join(home, 'user.key'),
    epochPath: join(home, 'daemon.epoch'),
    buildHash: env['CAPTAIN_BUILD_HASH'] ?? 'dev',
    capPath: capPathFrom(env['CAPTAIN_CAP_PATH'], repoBin),
    claudePath: env['CAPTAIN_CLAUDE_PATH'],
    sandbox:
      env['CAPTAIN_SANDBOX'] === '0'
        ? undefined
        : {
            userHome: env['HOME'] ?? homedir(),
            allowedDomains: [
              ...DEFAULT_ALLOWED_DOMAINS,
              ...domains(env['CAPTAIN_SANDBOX_DOMAINS']),
            ],
          },
    webPort: webPort(env, home),
    uiDir: resolve(
      env['CAPTAIN_UI_DIR'] ??
        (import.meta.dirname.endsWith('src')
          ? join(import.meta.dirname, '../../ui/dist-web')
          : join(import.meta.dirname, 'ui')),
    ),
    test: env['CAPTAIN_TEST'] === '1',
    dbPath: join(home, 'captain.db'),
    // config.json (§15) arrives later; until then env, else the directory the daemon started in.
    workspace: resolve(env['CAPTAIN_WORKSPACE'] ?? process.cwd()),
    defaultModel: env['CAPTAIN_DEFAULT_MODEL'] ?? 'opus',
    captainModel: env['CAPTAIN_CAPTAIN_MODEL'] ?? env['CAPTAIN_DEFAULT_MODEL'] ?? 'opus',
    fakeAgent: env['CAPTAIN_TEST'] === '1' ? env['CAPTAIN_TEST_FAKE_AGENT'] : undefined,
    approvalWaitMs: seconds(env['CAPTAIN_APPROVAL_WAIT_S'], DEFAULT_APPROVAL_WAIT_S) * 1000,
    agentLimits: DEFAULT_AGENT_LIMITS,
    crashLoop: {
      count: 3,
      // Chaos tests kill the daemon faster than once every 20 s; they shrink the window.
      windowMs:
        env['CAPTAIN_TEST'] === '1' && env['CAPTAIN_TEST_CRASH_WINDOW_MS'] !== undefined
          ? Number(env['CAPTAIN_TEST_CRASH_WINDOW_MS'])
          : 60_000,
    },
    coalesceMs: seconds(env['CAPTAIN_COALESCE_S'], 60) * 1000,
    wakeMinIntervalMs: seconds(env['CAPTAIN_WAKE_MIN_INTERVAL_S'], 300) * 1000,
    escalateMs: seconds(env['CAPTAIN_ESCALATE_S'], 30 * 60) * 1000,
    githubWatch: githubWatch(env, home),
    checkpointEveryMs: seconds(env['CAPTAIN_CHECKPOINT_EVERY_MIN'], 120) * 60_000,
    checkpointAtCtxPct: Math.min(100, seconds(env['CAPTAIN_CHECKPOINT_AT_CTX_PCT'], 70)),
    captainAskTtlMs: seconds(env['CAPTAIN_ASK_TTL_H'], 72) * 3_600_000,
    captainTickMs:
      env['CAPTAIN_TEST'] === '1' && env['CAPTAIN_TEST_CAPTAIN_TICK_MS'] !== undefined
        ? Number(env['CAPTAIN_TEST_CAPTAIN_TICK_MS'])
        : 60_000,
    ...(env['CAPTAIN_TEST'] === '1' && env['CAPTAIN_TEST_COMMENT_BATCH_MS'] !== undefined
      ? { commentBatchMs: Number(env['CAPTAIN_TEST_COMMENT_BATCH_MS']) }
      : {}),
    autoPr:
      env['CAPTAIN_TEST'] === '1' ? env['CAPTAIN_AUTO_PR'] === '1' : env['CAPTAIN_AUTO_PR'] !== '0',
    verify: {
      model: env['CAPTAIN_VERIFIER_MODEL'] ?? 'haiku',
      auto:
        env['CAPTAIN_TEST'] === '1'
          ? env['CAPTAIN_AUTO_VERIFY'] === '1'
          : env['CAPTAIN_AUTO_VERIFY'] !== '0',
      commandTimeoutMs: seconds(env['CAPTAIN_VERIFY_TIMEOUT_S'], 600) * 1000,
    },
    planCheckOnSubmit:
      env['CAPTAIN_TEST'] === '1'
        ? env['CAPTAIN_PLAN_CHECK_ON_SUBMIT'] === '1'
        : env['CAPTAIN_PLAN_CHECK_ON_SUBMIT'] !== '0',
    workerHandover:
      env['CAPTAIN_TEST'] === '1'
        ? env['CAPTAIN_WORKER_HANDOVER'] === '1'
        : env['CAPTAIN_WORKER_HANDOVER'] !== '0',
    dbBackup: {
      enabled:
        env['CAPTAIN_TEST'] === '1'
          ? env['CAPTAIN_DB_BACKUP'] === '1'
          : env['CAPTAIN_DB_BACKUP'] !== '0',
      keep: Math.max(1, Math.floor(seconds(env['CAPTAIN_DB_BACKUP_KEEP'], 7))),
      intervalMs: seconds(env['CAPTAIN_DB_BACKUP_EVERY_MIN'], 1440) * 60_000,
      // Out of the way of startup work (reconcile, resumes); tests want it at once.
      startDelayMs: env['CAPTAIN_TEST'] === '1' ? 0 : 60_000,
    },
    terminal: {
      keyframeEveryMs:
        env['CAPTAIN_KEYFRAME_EVERY_MIN'] === 'off'
          ? 0
          : env['CAPTAIN_KEYFRAME_EVERY_MIN'] === undefined
            ? null
            : Math.round(seconds(env['CAPTAIN_KEYFRAME_EVERY_MIN'], 5) * 60_000),
    },
    scheduler: {
      enabled:
        env['CAPTAIN_TEST'] === '1'
          ? env['CAPTAIN_SCHEDULER'] === '1'
          : env['CAPTAIN_SCHEDULER'] !== '0',
      maxWorkers: Math.max(1, seconds(env['CAPTAIN_MAX_WORKERS'], 3)),
      settleMs: seconds(
        env['CAPTAIN_SCHEDULER_SETTLE_MS'],
        env['CAPTAIN_TEST'] === '1' ? 300 : 3000,
      ),
    },
  };
}

/** A positive number of seconds from the environment, else the default. */
/**
 * Claude's dialog is on screen the whole time the hook waits, so waiting long only keeps Needs you
 * able to answer. A minute under the hook's own 24 h timeout (adapters' settings), so Captain is the
 * one that gives up and can say so on the card.
 */
const DEFAULT_APPROVAL_WAIT_S = 24 * 60 * 60 - 60;

function seconds(raw: string | undefined, fallback: number): number {
  const n = raw === undefined ? NaN : Number(raw);
  return Number.isFinite(n) && n > 0 ? n : fallback;
}

/** Extra sandbox hosts: comma-separated, blanks dropped. */
function domains(raw: string | undefined): string[] {
  return (raw ?? '')
    .split(',')
    .map((d) => d.trim())
    .filter((d) => d !== '');
}

function webPort(env: NodeJS.ProcessEnv, home: string): number | null {
  const raw = env['CAPTAIN_WEB_PORT'];
  if (raw === 'off') return null;
  if (raw !== undefined) {
    const n = Number(raw);
    if (!Number.isInteger(n) || n < 0 || n > 65535) throw new Error(`bad CAPTAIN_WEB_PORT ${raw}`);
    return n;
  }
  if (env['CAPTAIN_TEST'] === '1') return null;
  return home.endsWith('/.captain') ? 4797 : 4798;
}

/** The keyframe interval: the environment, else config.json `terminal.keyframeEveryMin`, else 5 min. */
export function keyframeEveryMsFrom(fromEnv: number | null, configMin: number | undefined): number {
  if (fromEnv !== null) return fromEnv;
  return Math.round((configMin ?? 5) * 60_000);
}
