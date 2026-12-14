import type { Files } from '../args.ts';
import type { Env } from '../env.ts';
import type { Out } from '../output.ts';

export interface LocalIo extends Out, Files {
  env: Env;
}

/**
 * Hand-written commands that must work without the daemon (§4.7): `cap hook` (writes a spool when
 * captaind is down), `cap daemon *`. Everything else is generated from the method table.
 */
export interface LocalCommand {
  path: readonly string[];
  summary: string;
  usage: string;
  run(args: readonly string[], io: LocalIo): Promise<number>;
}

export const LOCAL_COMMANDS: readonly LocalCommand[] = [];
