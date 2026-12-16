import type { GlobalOpts } from '../args.ts';
import { ATTACH_USAGE, processTty, runAttach } from './attach.ts';
import { runTuiCommand, TUI_USAGE } from './tui.ts';
import { DAEMON_USAGE, runDaemonCommand } from './daemon.ts';
import { runHook } from './hook.ts';
import type { LocalIo } from './io.ts';
import { DOCTOR_USAGE, runDoctor } from './doctor.ts';
import { runOpen } from './open.ts';
import { runSelfUpdate, SELF_UPDATE_USAGE } from './self-update.ts';
import { runUninstall, UNINSTALL_USAGE } from './uninstall.ts';

/**
 * Hand-written commands that must work without the daemon (§4.7): `capi hook` (writes a spool when
 * captaind is down), `capi daemon *`, and install upkeep (`self-update`, `uninstall`, `doctor`).
 * Everything else is generated from the method table.
 */
export interface LocalCommand {
  path: readonly string[];
  summary: string;
  usage: string;
  run(args: readonly string[], io: LocalIo, globals: GlobalOpts): Promise<number>;
}

export const LOCAL_COMMANDS: readonly LocalCommand[] = [
  {
    path: ['hook'],
    summary:
      'Deliver an agent hook payload (stdin) to the daemon; spools when it is down. Never fails.',
    usage: 'capi hook <event>   (run by agent hooks, not by hand)',
    run: (args) => runHook(args),
  },
  {
    path: ['daemon'],
    summary: 'Install and control the captaind LaunchAgent (macOS).',
    usage: DAEMON_USAGE,
    run: (args, io) =>
      runDaemonCommand(args, (line) => {
        io.stdout(`${line}\n`);
      }),
  },
  {
    path: ['run', 'attach'],
    summary:
      "Put a run's terminal in this one (raw passthrough). Ctrl+] detaches; the agent keeps running.",
    usage: ATTACH_USAGE,
    run: (args, io) => runAttach(args, io, { tty: processTty() }),
  },
  {
    path: ['tui'],
    summary:
      "Full-screen Captain in this terminal: tasks, Needs you, Captain chat, agents' real terminals.",
    usage: TUI_USAGE,
    run: (_args, io) => runTuiCommand(io),
  },
  {
    path: ['open'],
    summary:
      'Open the browser version, signed in with a one-time link. --print only prints the link.',
    usage: 'capi open [--print]',
    run: (args, io) => runOpen(args, io),
  },
  {
    path: ['self-update'],
    summary:
      'Install the newest signed release (or --from a tarball); refuses while runs are live unless --force.',
    usage: SELF_UPDATE_USAGE,
    run: (args, io, globals) => runSelfUpdate(args, io, globals),
  },
  {
    path: ['uninstall'],
    summary:
      'Remove the LaunchAgent, shims, builds and pinned Node; --purge also deletes the data directory.',
    usage: UNINSTALL_USAGE,
    run: (args, io, globals) => runUninstall(args, io, globals),
  },
  {
    path: ['doctor'],
    summary:
      'Check the install: native modules and pty, daemon, LaunchAgent, PATH clashes, claude, global hooks.',
    usage: DOCTOR_USAGE,
    run: (args, io, globals) => runDoctor(args, io, globals),
  },
];

export type { LocalIo } from './io.ts';
