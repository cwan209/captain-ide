import { execFile } from 'node:child_process';
import { promisify } from 'node:util';
import { METHODS } from '@captain/protocol';
import { connect } from '../client.ts';
import { buildHash, credential, socketPath } from '../env.ts';
import type { Files } from '../args.ts';
import type { Env } from '../env.ts';
import type { Out } from '../output.ts';

type OpenIo = Out & Files & { env: Env };

/**
 * `capi open`: ask the daemon for a one-time login link (web.login, user only) and open it in the
 * default browser (§9.4, §22.6). `--print` only prints it, e.g. to paste into another browser.
 */
export async function runOpen(args: readonly string[], io: OpenIo): Promise<number> {
  const print = args.includes('--print');
  const conn = await connect({
    socketPath: socketPath(io.env),
    buildHash: buildHash(io.env),
    clientVersion: buildHash(io.env),
    credential: credential(io.env, (p) => io.readFile(p)),
  });
  let url: string;
  try {
    url = METHODS['web.login'].result.parse(await conn.call('web.login', {}, {})).url;
  } finally {
    conn.close();
  }
  if (print || process.platform !== 'darwin') {
    io.stdout(`${url}\n`);
    return 0;
  }
  // execFile, not a shell: the URL is passed as one argument.
  await promisify(execFile)('open', [url]);
  io.stdout('opened Captain in your browser (the link works once, for 60 s)\n');
  return 0;
}
