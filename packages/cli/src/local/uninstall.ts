import { existsSync, readdirSync } from 'node:fs';
import { rm } from 'node:fs/promises';
import { join } from 'node:path';
import { CaptainError } from '@captain/protocol';
import { z } from 'zod';
import type { GlobalOpts } from '../args.ts';
import { runDaemonCommand } from './daemon.ts';
import type { LocalIo } from './io.ts';
import { CLI_NAME, installLayout, isOurShim, LEGACY_CLI_NAMES, refuseForAgents } from './layout.ts';

export const UNINSTALL_USAGE = `${CLI_NAME} uninstall [--purge] --yes   (preview with --dry-run)`;

export interface UninstallPlan {
  /** Paths removed, in order. */
  remove: string[];
  /** Kept on purpose (data), or left because they are not ours. */
  keep: string[];
  /** Worktrees under the data directory: agents' uncommitted work goes with --purge. */
  worktrees: string[];
  launchd: boolean;
}

/**
 * What `capi uninstall` removes (§7.8): the LaunchAgent, the shims install.sh wrote, the installed
 * builds and the pinned Node. The data directory (DB, run logs, worktrees, checkpoints) stays
 * unless --purge. A file with our shim's name that install.sh did not write is never touched.
 */
export function planUninstall(env: LocalIo['env'], purge: boolean): UninstallPlan {
  const l = installLayout(env);
  const remove: string[] = [];
  const keep: string[] = [];
  for (const name of [CLI_NAME, ...LEGACY_CLI_NAMES]) {
    const p = join(l.binDir, name);
    if (isOurShim(p)) remove.push(p);
    else if (existsSync(p)) keep.push(`${p} (not written by Captain)`);
  }
  const wtDir = join(l.home, 'worktrees');
  const worktrees = existsSync(wtDir) ? readdirSync(wtDir).map((n) => join(wtDir, n)) : [];
  if (purge) {
    if (existsSync(l.home)) remove.push(l.home);
  } else {
    for (const p of [l.daemonDir, l.runtimeDir]) if (existsSync(p)) remove.push(p);
    if (existsSync(l.home)) keep.push(`${l.home} (data: DB, run logs, worktrees; --purge removes)`);
  }
  return { remove, keep, worktrees, launchd: process.platform === 'darwin' };
}

export async function runUninstall(
  args: readonly string[],
  io: LocalIo,
  globals: GlobalOpts,
): Promise<number> {
  refuseForAgents(io.env, 'uninstall');
  let purge = false;
  for (const a of args) {
    if (a === '--purge') purge = true;
    else throw new CaptainError('usage', `unknown option ${a}`, UNINSTALL_USAGE);
  }
  const plan = planUninstall(io.env, purge);
  const say = (s: string) => {
    io.stdout(`${s}\n`);
  };

  const confirm = () =>
    new CaptainError(
      'confirm_required',
      'uninstall removes files and needs --yes',
      `the list is what would go; repeat with: ${CLI_NAME} uninstall${purge ? ' --purge' : ''} --yes`,
      plan,
    );
  if (globals.json && (globals.dryRun || !globals.yes)) {
    if (!globals.dryRun) throw confirm();
    io.stdout(`${JSON.stringify({ ok: true, data: plan })}\n`);
    return 0;
  }
  if (globals.dryRun || !globals.yes) {
    if (plan.launchd) say('would stop the daemon and remove its LaunchAgent');
    for (const p of plan.remove) say(`would remove ${p}`);
    for (const p of plan.keep) say(`would keep   ${p}`);
    if (plan.remove.length === 0 && !plan.launchd)
      say('nothing to remove: Captain is not installed here');
    if (purge && plan.worktrees.length > 0) {
      say(
        `WARNING: ${String(plan.worktrees.length)} worktree(s) with agents' work would be deleted; ` +
          'commit or push what you want first, then run `git worktree prune` in your repository',
      );
    }
    if (globals.dryRun) return 0;
    throw confirm();
  }

  if (plan.launchd) {
    // Stops the daemon too: bootout sends SIGTERM and unloads it.
    await runDaemonCommand(['uninstall'], say);
  }
  for (const p of plan.remove) {
    await removeTree(p);
    say(`removed ${p}`);
  }
  for (const p of plan.keep) say(`kept    ${p}`);
  say('Captain is uninstalled');
  return 0;
}

/**
 * rm -r that survives a process still writing into the tree (a daemon that outlived the launchd
 * wait, an agent flushing on exit): ENOTEMPTY means a file appeared mid-walk, so walk again.
 */
export async function removeTree(
  path: string,
  remove: (p: string) => Promise<void> = (p) => rm(p, { recursive: true, force: true }),
  tries = 5,
): Promise<void> {
  for (let i = 1; ; i++) {
    try {
      await remove(path);
      return;
    } catch (e) {
      const code = z.object({ code: z.string() }).safeParse(e).data?.code;
      if (i >= tries || (code !== 'ENOTEMPTY' && code !== 'EBUSY')) throw e;
      await new Promise((r) => setTimeout(r, 200 * i));
    }
  }
}
