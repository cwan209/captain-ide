import type { Files } from '../args.ts';
import type { Env } from '../env.ts';
import type { Out } from '../output.ts';

/** What a local command gets instead of the process globals, so tests can run it in-process. */
export interface LocalIo extends Out, Files {
  env: Env;
}
