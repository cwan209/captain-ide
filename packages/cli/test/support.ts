import type { ClientOptions, Connection } from '../src/client.ts';
import type { Io } from '../src/main.ts';

/** Split an example command line like a shell would (quotes, trailing `# comment`). */
export function shellSplit(line: string): string[] {
  const out: string[] = [];
  let cur = '';
  let quote: '"' | "'" | null = null;
  let has = false;
  for (const ch of line) {
    if (quote) {
      if (ch === quote) quote = null;
      else cur += ch;
    } else if (ch === '"' || ch === "'") {
      quote = ch;
      has = true;
    } else if (ch === '#' && !has && cur === '') {
      break;
    } else if (/\s/.test(ch)) {
      if (has || cur) out.push(cur);
      cur = '';
      has = false;
    } else {
      cur += ch;
    }
  }
  if (has || cur) out.push(cur);
  return out;
}

export interface Captured {
  io: Io;
  stdout: () => string;
  stderr: () => string;
  calls: { method: string; params: unknown; opts: unknown }[];
  connectOpts: () => ClientOptions | undefined;
}

/** In-process Io with a fake daemon: `respond` plays the daemon's handler. */
export function capture(
  argv: readonly string[],
  respond: (method: string, params: unknown) => unknown = () => ({}),
  env: Record<string, string> = {},
  files: Record<string, string> = {},
): Captured {
  let out = '';
  let err = '';
  let seen: ClientOptions | undefined;
  const calls: Captured['calls'] = [];
  const io: Io = {
    argv,
    env: { CAPTAIN_HOME: '/nonexistent-captain-home', ...env },
    stdout: (t) => (out += t),
    stderr: (t) => (err += t),
    readFile: (p) => {
      const f = files[p];
      if (f === undefined) throw new Error(`ENOENT ${p}`);
      return f;
    },
    readStdin: () => files['-'] ?? '',
    connect: (opts): Promise<Connection> => {
      seen = opts;
      return Promise.resolve({
        actor: 'user',
        call: (method, params, opts) => {
          calls.push({ method, params, opts });
          try {
            return Promise.resolve(respond(method, params));
          } catch (e) {
            return Promise.reject(e instanceof Error ? e : new Error(String(e)));
          }
        },
        close: () => undefined,
      });
    },
  };
  return { io, stdout: () => out, stderr: () => err, calls, connectOpts: () => seen };
}
