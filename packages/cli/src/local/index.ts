import type { Files } from '../args.ts';
import type { Env } from '../env.ts';
import type { Out } from '../output.ts';
import { DAEMON_USAGE, runDaemonCommand } from './daemon.ts';
import { runHook } from './hook.ts';
import { runOpen } from './open.ts';

export interface LocalIo extends Out, Files {
  env: Env;
}

/**
 * Hand-written commands that must work without the daemon (§4.7): `capi hook` (writes a spool when
 * captaind is down), `capi daemon *`. Everything else is generated from the method table.
 */
export interface LocalCommand {
  path: readonly string[];
  summary: string;
  usage: string;
  run(args: readonly string[], io: LocalIo): Promise<number>;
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
    path: ['open'],
    summary:
      'Open the browser version, signed in with a one-time link. --print only prints the link.',
    usage: 'capi open [--print]',
    run: (args, io) => runOpen(args, io),
  },
];
