import { homedir } from 'node:os';
import { join, resolve } from 'node:path';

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
  /** `cap` that agents and hooks call: the copy installed with this daemon (§7.7). */
  capPath: string;
  /** Agent executable for the Claude adapter (default `claude` on the agent's PATH). */
  claudePath: string | undefined;
  /** CAPTAIN_TEST=1: test-only methods and short timeouts. */
  test: boolean;
  dbPath: string;
  /** The one directory runs work in (§15: one workspace per daemon). Worktrees per task come in M2. */
  workspace: string;
  defaultModel: string;
  /** Test mode only: the black-box harness's fake agent replaces claude. */
  fakeAgent: string | undefined;
}

export function loadConfig(env: NodeJS.ProcessEnv = process.env): DaemonConfig {
  const home = resolve(
    env['CAPTAIN_HOME'] ??
      join(homedir(), env['CAPTAIN_DEV'] === '1' ? '.captain-dev' : '.captain'),
  );
  const repoBin = resolve(import.meta.dirname, '../../cli/bin/cap');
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
    capPath: env['CAPTAIN_CAP_PATH'] ?? repoBin,
    claudePath: env['CAPTAIN_CLAUDE_PATH'],
    test: env['CAPTAIN_TEST'] === '1',
    dbPath: join(home, 'captain.db'),
    // config.json (§15) arrives later; until then env, else the directory the daemon started in.
    workspace: resolve(env['CAPTAIN_WORKSPACE'] ?? process.cwd()),
    defaultModel: env['CAPTAIN_DEFAULT_MODEL'] ?? 'opus',
    fakeAgent: env['CAPTAIN_TEST'] === '1' ? env['CAPTAIN_TEST_FAKE_AGENT'] : undefined,
  };
}
