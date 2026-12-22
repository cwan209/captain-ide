// The desktop tier (`run.ts --desktop`, macOS): the Captain.app that install.sh put in the run's
// HOME, then the real app window driven through gpui-kit's driver, a screenshot of the window after
// each step. The driver needs a debug build with the `driver` feature, so the window under test is
// that build of the same checkout; the installed release app is checked for what install.sh owes
// (where it is, its signature, its build hash).
//
// The journey follows the desktop lines as they land (g1-lines.md "S"): a step whose page is not on
// main yet is skipped with that reason, not failed. Steps: open → frame → connected → daemon
// restart → reconnected → new task → its terminal → Needs-you card answered → task marked done →
// (window closed, daemon stopped) the app starts the daemon itself.
import { execFile, spawn, type ChildProcess } from 'node:child_process';
import { existsSync, readFileSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { promisify } from 'node:util';
import { Driver } from './driver.ts';
import { runDesktopAutostart } from './journey-desktop-start.ts';
import { runDesktopWork } from './journey-desktop-work.ts';
import type { Recorder } from './steps.ts';

const REPO_ROOT = resolve(import.meta.dirname, '../..');
const run = promisify(execFile);
const JOURNEY = 'Desktop app';
/** The window size the driver gives the app, so screenshots compare across runs. */
export const DESKTOP_SIZE = '1440x900';

export interface DesktopDeps {
  /** The run's fake HOME (install.sh put Captain.app in its Applications). */
  fakeHome: string;
  /** The run's Captain home. */
  captainHome: string;
  /** Short directory for the driver socket (a Unix socket path must stay under ~104 bytes). */
  socketDir: string;
  /** The environment the run's CLI gets (HOME, PATH, CAPTAIN_HOME…). */
  env: NodeJS.ProcessEnv;
  /** Stops the run's daemon and waits until nothing answers. */
  stopDaemon: () => Promise<string>;
  /** launchd runs the daemon (`--launchd`), not the test. */
  launchd: boolean;
  /** Stops and starts the run's daemon; resolves with what it did. */
  restartDaemon: () => Promise<string>;
  /** The run's `capi` (its fake HOME and Captain home). */
  capi: (args: readonly string[]) => Promise<string>;
  /** The run hands this pid to its slot, which kills it on release. */
  ownProcess: (pid: number) => void;
  log: (line: string) => void;
}

export async function runDesktopJourney(rec: Recorder, d: DesktopDeps): Promise<void> {
  const app = join(d.fakeHome, 'Applications', 'Captain.app');
  const targetDir = join(REPO_ROOT, 'rust', 'target', 'smoke-desktop');
  const bin = join(targetDir, 'debug', 'captain-desktop');
  let child: ChildProcess | undefined;
  let driver: Driver | undefined;

  await rec.step(
    {
      id: 'desktop-installed',
      journey: JOURNEY,
      title: 'install.sh put a signed Captain.app of this build in ~/Applications',
      expect:
        "Captain.app is in the run HOME's Applications folder, `codesign --verify --strict` passes, and its CaptainBuildHash equals the installed daemon's BUILD_HASH.",
      textOnly: true,
    },
    ['install'],
    async (ctx) => {
      if (!existsSync(app)) throw new Error(`${app} is missing`);
      const sig = await run('codesign', ['--verify', '--strict', '--verbose=2', app]);
      ctx.note(`$ codesign --verify --strict ${app}\n${sig.stdout}${sig.stderr}`.trim());
      const plist = join(app, 'Contents', 'Info.plist');
      const { stdout } = await run('/usr/libexec/PlistBuddy', [
        '-c',
        'Print :CaptainBuildHash',
        plist,
      ]);
      const want = readFileSync(
        join(d.captainHome, 'daemon', 'current', 'BUILD_HASH'),
        'utf8',
      ).trim();
      ctx.note(`CaptainBuildHash ${stdout.trim()}, daemon BUILD_HASH ${want}`);
      if (stdout.trim() !== want) throw new Error('the app and the daemon are different builds');
    },
  );

  await rec.step(
    {
      id: 'desktop-driver-build',
      journey: JOURNEY,
      title: 'Build the app with the UI driver (debug, `--features driver`) from this checkout',
      expect: 'cargo finishes without an error.',
      textOnly: true,
    },
    [],
    async (ctx) => {
      const r = await run(
        'cargo',
        [
          'build',
          '-p',
          'captain-desktop',
          '--bin',
          'captain-desktop',
          '--features',
          'driver',
          '--locked',
        ],
        {
          cwd: join(REPO_ROOT, 'rust'),
          env: { ...process.env, CARGO_TARGET_DIR: targetDir },
          maxBuffer: 64 * 1024 * 1024,
        },
      );
      ctx.note(r.stderr.trim().split('\n').slice(-3).join('\n'));
    },
  );

  try {
    await rec.step(
      {
        id: 'desktop-open',
        journey: JOURNEY,
        title:
          "Open the app: its window shows the Captain frame and is connected to the run's daemon",
        expect:
          'A Captain window with the title bar (a Home button, breadcrumbs) and a left sidebar. No "disconnected" / reconnecting notice in the title bar.',
      },
      ['desktop-driver-build', 'daemon-up'],
      async (ctx) => {
        const sock = join(d.socketDir, 'driver.sock');
        child = spawn(bin, [], {
          env: { ...d.env, GPUI_KIT_DRIVER: `socket:${sock}`, GPUI_KIT_DRIVER_SIZE: DESKTOP_SIZE },
          stdio: ['ignore', 'pipe', 'pipe'],
        });
        if (child.pid !== undefined) d.ownProcess(child.pid);
        let out = '';
        child.stdout?.on('data', (b: Buffer) => (out += b.toString()));
        child.stderr?.on('data', (b: Buffer) => (out += b.toString()));
        driver = await Driver.connect(sock, 60_000).catch((e: unknown) => {
          throw new Error(`${e instanceof Error ? e.message : String(e)}\napp output:\n${out}`);
        });
        const shooter = driver;
        rec.attachShooter(async (path) => {
          await shooter.must(`screenshot ${path}`);
        });
        ctx.note(JSON.stringify(await driver.must('windows')));
        if (!(await driver.waitFor('id:home', 20_000)))
          throw new Error(
            'no Home button (id:home): the desktop frame (line F) is not in this build',
          );
        // The title bar shows `connection` only while the store is not connected.
        const deadline = Date.now() + 20_000;
        while (await driver.present('id:connection')) {
          if (Date.now() > deadline)
            throw new Error('still not connected to the daemon after 20 s');
          await new Promise((r) => setTimeout(r, 500));
        }
        ctx.note('connected: no id:connection notice in the title bar');
      },
    );

    await rec.step(
      {
        id: 'desktop-reconnect',
        journey: JOURNEY,
        title: 'Restart the daemon under the open app: the app reconnects by itself',
        expect:
          'The same Captain window, connected again: no reconnecting notice in the title bar. The window may look exactly as before the restart; the evidence says that the daemon was restarted and that the app reconnected (a restart too quick to see the notice is fine).',
      },
      ['desktop-open'],
      async (ctx) => {
        const dr = driver;
        if (dr === undefined) throw new Error('no driver');
        ctx.note(await d.restartDaemon());
        const sawNotice = await dr.waitFor('id:connection', 5_000);
        ctx.note(
          sawNotice ? 'saw the reconnecting notice' : 'the restart was too quick to see the notice',
        );
        const deadline = Date.now() + 30_000;
        while (await dr.present('id:connection')) {
          if (Date.now() > deadline) throw new Error('did not reconnect within 30 s');
          await new Promise((r) => setTimeout(r, 500));
        }
        ctx.note('the app reconnected by itself: no id:connection notice in the title bar');
      },
    );

    const newTask = {
      id: 'desktop-new-task',
      journey: JOURNEY,
      title: 'Open New task (⌘N or the sidebar), describe it, no plan, give it to Captain',
      expect:
        "The app is on Home, the Captain chat shows the description as the person's message, and the evidence shows `capi task tree` listing the title it names.",
    };
    const dr = driver;
    let taskTitle = '';
    if (!rec.passed('desktop-open') || dr === undefined) {
      rec.skip(newTask, 'needs desktop-open');
    } else {
      await dr.send('key cmd-n');
      if (
        !(await dr.waitFor('id:new-task-description', 3_000)) &&
        (await dr.present('id:sidebar-new'))
      )
        await dr.send('click id:sidebar-new');
      if (!(await dr.waitFor('id:new-task-description', 3_000))) {
        rec.pending(newTask, 'neither ⌘N nor the sidebar opens the New task page yet (lines F/H)');
      } else {
        await rec.step(newTask, ['desktop-open'], async (ctx) => {
          const title = `Desktop smoke ${String(Date.now() % 100_000)}`;
          taskTitle = title;
          await dr.must('click id:new-task-plan');
          await dr.must('click id:new-task-description');
          await dr.must(
            `type One task titled "${title}": reply with the single word done, edit no file. Done when the reply is the word done.`,
          );
          await dr.must('click id:new-task-submit');
          // Captain makes the task in its own turn: a real model call, and maybe its first start.
          const deadline = Date.now() + 180_000;
          while (!(await d.capi(['task', 'tree'])).includes(title)) {
            if (Date.now() > deadline)
              throw new Error(`Captain made no task "${title}" within 180 s`);
            await new Promise((r) => setTimeout(r, 2_000));
          }
          const tree = await d.capi(['task', 'tree']);
          ctx.note(`$ capi task tree\n${tree}`);
        });
      }
    }

    if (dr !== undefined && rec.passed('desktop-open'))
      await runDesktopWork(rec, dr, { capi: d.capi }, taskTitle);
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
    d.log('smoke: desktop app closed');
  }

  await runDesktopAutostart(rec, {
    bin,
    env: d.env,
    socketDir: d.socketDir,
    captainHome: d.captainHome,
    size: DESKTOP_SIZE,
    capi: d.capi,
    stopDaemon: d.stopDaemon,
    launchd: d.launchd,
    restartDaemon: d.restartDaemon,
    ownProcess: d.ownProcess,
  });
}
