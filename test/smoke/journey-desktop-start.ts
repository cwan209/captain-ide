// The desktop journey's last step: with no daemon for the Captain home, opening the app starts one
// itself (store/start.rs: `capi daemon start`, else a detached `capi daemon run`) and connects. Runs
// after the main window is closed. Under launchd the app's `capi daemon start` starts the installed
// agent, as on a person's Mac, and that daemon stays for the rest of the smoke. Otherwise the app's
// daemon is stopped by its pid and the run's own foreground daemon comes back.
import { spawn, type ChildProcess } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { Driver } from './driver.ts';
import type { Recorder } from './steps.ts';

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

export interface StartDeps {
  /** The driver build of captain-desktop. */
  bin: string;
  env: NodeJS.ProcessEnv;
  socketDir: string;
  captainHome: string;
  size: string;
  capi: (args: readonly string[]) => Promise<string>;
  /** Stops the run's daemon and waits until nothing answers. */
  stopDaemon: () => Promise<string>;
  launchd: boolean;
  restartDaemon: () => Promise<string>;
  ownProcess: (pid: number) => void;
}

function alive(pid: number): boolean {
  try {
    process.kill(pid, 0);
    return true;
  } catch {
    return false;
  }
}

async function stopPid(pid: number): Promise<string> {
  try {
    process.kill(pid, 'SIGTERM');
  } catch {
    return `pid ${String(pid)} had exited`;
  }
  for (let i = 0; i < 30 && alive(pid); i++) await sleep(500);
  if (!alive(pid)) return `stopped pid ${String(pid)}`;
  process.kill(pid, 'SIGKILL');
  return `pid ${String(pid)} ignored SIGTERM for 15 s: killed`;
}

export async function runDesktopAutostart(rec: Recorder, d: StartDeps): Promise<void> {
  const spec = {
    id: 'desktop-autostart',
    journey: 'Desktop app',
    title: 'With no daemon running, open the app: it starts the daemon itself and connects',
    expect:
      'A Captain window with the title bar and sidebar and no "disconnected" / connecting notice. The evidence shows `capi status` failing before the app opened and answering after, with the daemon pid the app started.',
  };
  let child: ChildProcess | undefined;
  let driver: Driver | undefined;
  let appDaemon = 0;
  try {
    await rec.step(spec, ['desktop-open'], async (ctx) => {
      ctx.note(await d.stopDaemon());
      const before = await d.capi(['status']).then(
        (s) => `answered (unexpected):\n${s}`,
        (e: unknown) => `failed as expected: ${String(e).split('\n')[0] ?? ''}`,
      );
      ctx.note(`$ capi status before opening the app: ${before}`);
      if (before.startsWith('answered')) throw new Error('a daemon still answers');
      const sock = join(d.socketDir, 'driver2.sock');
      child = spawn(d.bin, [], {
        // The PATH an app opened from Finder or the Dock gets: no ~/.local/bin, so the app must find
        // the installed capi on its own.
        env: {
          ...d.env,
          PATH: '/usr/bin:/bin:/usr/sbin:/sbin',
          GPUI_KIT_DRIVER: `socket:${sock}`,
          GPUI_KIT_DRIVER_SIZE: d.size,
        },
        stdio: 'ignore',
      });
      if (child.pid !== undefined) d.ownProcess(child.pid);
      driver = await Driver.connect(sock, 60_000);
      const shooter = driver;
      rec.attachShooter(async (path) => {
        await shooter.must(`screenshot ${path}`);
      });
      if (!(await driver.waitFor('id:home', 20_000))) throw new Error('no Home button');
      const deadline = Date.now() + 40_000;
      while (await driver.present('id:connection')) {
        if (Date.now() > deadline) throw new Error('not connected 40 s after opening');
        await sleep(500);
      }
      const pidFile = join(d.captainHome, 'captaind.pid');
      appDaemon = Number(readFileSync(pidFile, 'utf8').trim());
      if (!d.launchd && Number.isInteger(appDaemon) && appDaemon > 0) d.ownProcess(appDaemon);
      ctx.note(`daemon pid ${String(appDaemon)} (from ${pidFile})`);
      ctx.note(`$ capi status after\n${await d.capi(['status'])}`);
      await sleep(1_000);
    });
  } finally {
    rec.attachShooter(undefined);
    if (driver !== undefined) {
      await driver.send('quit');
      driver.close();
    }
    if (child?.pid !== undefined && child.exitCode === null) {
      try {
        process.kill(child.pid, 'SIGTERM');
      } catch {
        // gone
      }
    }
    // A daemon the app started is ours to stop even when the step failed after starting it.
    if (!d.launchd && appDaemon === 0) {
      try {
        appDaemon = Number(readFileSync(join(d.captainHome, 'captaind.pid'), 'utf8').trim()) || 0;
      } catch {
        appDaemon = 0;
      }
    }
    if (!d.launchd && appDaemon > 0) await stopPid(appDaemon);
    // Under launchd the app started it; only a failed step leaves it down.
    if (!d.launchd || !rec.passed(spec.id)) await d.restartDaemon();
  }
}
