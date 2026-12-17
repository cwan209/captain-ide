import { createHash } from 'node:crypto';
import { join } from 'node:path';
import { cleanNotice, osascriptArgs } from './notify.ts';

/**
 * Terminal.app ignores OSC 9, and a notice from `osascript` is filed under Script Editor: where
 * Script Editor's notifications are off (Luke's Mac since 12/12) it never shows (#184). So the TUI
 * builds a small applet of its own with the system's `osacompile`, once, under ~/.captain: macOS
 * lists it as "Captain" in Notifications, apart from Script Editor. Nothing is downloaded.
 *
 * The applet reads the text from a file beside it, never from its own source, so a task title
 * cannot become AppleScript; nothing is written inside the bundle, which would break its seal.
 */
export const NOTIFIER_SCRIPT = [
  'on run',
  '  set f to (POSIX path of (path to me)) & "../notice.txt"',
  '  set t to read (POSIX file f) as «class utf8»',
  '  display notification t with title "Captain"',
  // A moment to post it before the applet quits.
  '  delay 1',
  'end run',
  '',
].join('\n');

export interface NotifierDeps {
  /** ~/.captain (CAPTAIN_HOME). */
  home: string;
  run: (cmd: string, args: readonly string[]) => Promise<void>;
  exists: (path: string) => boolean;
  readText: (path: string) => string | null;
  writeText: (path: string, text: string) => void;
  mkdir: (path: string) => void;
}

export function notifierPaths(home: string): {
  dir: string;
  app: string;
  script: string;
  stamp: string;
  notice: string;
} {
  const dir = join(home, 'notifier');
  return {
    dir,
    app: join(dir, 'Captain.app'),
    script: join(dir, 'notifier.applescript'),
    stamp: join(dir, 'version'),
    notice: join(dir, 'notice.txt'),
  };
}

const VERSION = createHash('sha256').update(NOTIFIER_SCRIPT).digest('hex').slice(0, 12);

/**
 * A desktop notifier for Terminal.app: the applet when it can be built, plain osascript (Script
 * Editor's notices) when not. Builds lazily on the first notice and again when the script changes.
 */
export function macNotifier(deps: NotifierDeps): (text: string) => Promise<void> {
  const p = notifierPaths(deps.home);
  let ready: Promise<boolean> | null = null;
  const build = async (): Promise<boolean> => {
    try {
      if (deps.exists(p.app) && deps.readText(p.stamp) === VERSION) return true;
      deps.mkdir(p.dir);
      deps.writeText(p.script, NOTIFIER_SCRIPT);
      await deps.run('osacompile', ['-o', p.app, p.script]);
      deps.writeText(p.stamp, VERSION);
      return true;
    } catch {
      return false;
    }
  };
  return async (text: string) => {
    ready ??= build();
    if (await ready) {
      try {
        deps.writeText(p.notice, cleanNotice(text));
        // -g: in the background, so the terminal keeps focus; -n: a second notice while the first
        // applet still runs gets its own run instead of being dropped.
        await deps.run('open', ['-g', '-n', p.app]);
        return;
      } catch {
        // Fall through to Script Editor's notice: better a notice that may be muted than none.
      }
    }
    await deps.run('osascript', osascriptArgs(text)).catch(() => undefined);
  };
}
