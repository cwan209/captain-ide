import { execFile } from 'node:child_process';
import { existsSync } from 'node:fs';
import { homedir, userInfo } from 'node:os';
import { basename, join } from 'node:path';

/**
 * Starting captaind when the app can't reach it (§7.1): the app asks launchd to start the user
 * LaunchAgent; it never runs the daemon as its own child, so the daemon keeps launchd's restart
 * policy and outlives the window. Without the LaunchAgent there is nothing safe to start, so the
 * person gets the one command that installs it.
 */

/** Same rule as the CLI's `labelFor` (cli/src/local/daemon.ts); the two tests share cases. */
export function launchdLabel(home: string): string {
  const name = basename(home);
  return name === '.captain'
    ? 'dev.captain.daemon'
    : `dev.captain.daemon.${name.replace(/^\./, '').replaceAll(/[^\w-]/g, '-')}`;
}

export type KickstartResult =
  | { kind: 'started' }
  | { kind: 'not_installed'; plist: string }
  | { kind: 'failed'; detail: string }
  | { kind: 'unsupported' };

export type Launchctl = (args: readonly string[]) => Promise<{ ok: boolean; out: string }>;

const realLaunchctl: Launchctl = (args) =>
  new Promise((resolve) => {
    execFile('launchctl', [...args], { timeout: 10_000 }, (err, stdout, stderr) => {
      resolve({ ok: err === null, out: `${stdout}${stderr}`.trim() || (err?.message ?? '') });
    });
  });

export interface KickstartOptions {
  home: string;
  platform?: NodeJS.Platform;
  uid?: number;
  launchAgentsDir?: string;
  launchctl?: Launchctl;
  exists?: (path: string) => boolean;
}

export async function kickstartDaemon(o: KickstartOptions): Promise<KickstartResult> {
  if ((o.platform ?? process.platform) !== 'darwin') return { kind: 'unsupported' };
  const run = o.launchctl ?? realLaunchctl;
  const label = launchdLabel(o.home);
  const domain = `gui/${String(o.uid ?? userInfo().uid)}`;
  const plist = join(
    o.launchAgentsDir ?? join(homedir(), 'Library', 'LaunchAgents'),
    `${label}.plist`,
  );
  if (!(o.exists ?? existsSync)(plist)) return { kind: 'not_installed', plist };
  let r = await run(['kickstart', `${domain}/${label}`]);
  if (r.ok) return { kind: 'started' };
  // Installed but unloaded (booted out, or never bootstrapped after a copy): load it, which starts it
  // (RunAtLoad).
  r = await run(['bootstrap', domain, plist]);
  if (r.ok) return { kind: 'started' };
  return { kind: 'failed', detail: r.out };
}

/** The banner line for each outcome; `null` when there is nothing to add to "unreachable". */
export function kickstartHint(r: KickstartResult, home: string): string | null {
  switch (r.kind) {
    case 'started':
      return 'Asked launchd to start captaind; connecting…';
    case 'not_installed':
      return 'captaind is not installed as a login item. Run `capi daemon install` once.';
    case 'failed':
      return `Could not start captaind (${r.detail}). Logs: ${join(home, 'logs', 'captaind.err.log')}`;
    case 'unsupported':
      return null;
  }
}

/**
 * Calls `kickstart` at most once per `everyMs` while the app stays disconnected, so a daemon that
 * crashes on start is not restarted in a tight loop on top of launchd's own throttle.
 */
export class DaemonStarter {
  private lastAt = -Infinity;
  private inFlight = false;
  private readonly start: () => Promise<KickstartResult>;
  private readonly everyMs: number;
  private readonly now: () => number;

  constructor(
    start: () => Promise<KickstartResult>,
    everyMs = 30_000,
    now: () => number = Date.now,
  ) {
    this.start = start;
    this.everyMs = everyMs;
    this.now = now;
  }

  async maybeStart(): Promise<KickstartResult | null> {
    if (this.inFlight || this.now() - this.lastAt < this.everyMs) return null;
    this.inFlight = true;
    this.lastAt = this.now();
    try {
      return await this.start();
    } finally {
      this.inFlight = false;
    }
  }
}
