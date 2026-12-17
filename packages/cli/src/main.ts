import {
  CaptainError,
  type CallOptions,
  isMethodName,
  type MethodDef,
  METHODS,
} from '@captain/protocol';
import {
  extractGlobals,
  type Files,
  type GlobalOpts,
  parseParams,
  validateParams,
} from './args.ts';
import { connect as defaultConnect, type ClientOptions, type Connection } from './client.ts';
import { buildCommands } from './commands.ts';
import { buildHash, credential, type Env, socketPath } from './env.ts';
import { commandHelp, helpIndex, helpText, type LocalCommandInfo, schemaOf } from './help.ts';
import { LOCAL_COMMANDS } from './local/index.ts';
import { nextStep, type Out, printError, printResult, toCaptainError } from './output.ts';

export interface Io extends Out, Files {
  argv: readonly string[];
  env: Env;
  /** Injected in tests; the real one opens the Unix socket. */
  connect?: (opts: ClientOptions) => Promise<Connection>;
}

const BUILTIN: readonly LocalCommandInfo[] = [
  {
    path: ['help'],
    summary: 'List commands (--json: with methods and permissions).',
    usage: 'capi help [noun] [--json]',
  },
  {
    path: ['schema'],
    summary: 'JSON Schema of the method table, or of one noun or method.',
    usage: 'capi schema [noun|method] --json',
  },
  {
    path: ['call'],
    summary: 'Call any method directly with JSON params.',
    usage: "capi call <method> --params '<json>'",
  },
];

/** Entry point. Returns the exit code (§10.3); never throws, never reads a TTY. */
export async function main(io: Io): Promise<number> {
  let globals: GlobalOpts = {
    json: io.env['CAP_OUTPUT'] === 'json',
    help: false,
    dryRun: false,
    yes: false,
  };
  try {
    const extracted = extractGlobals(io.argv, io.env);
    globals = extracted.globals;
    return await run(io, globals, extracted.rest);
  } catch (e) {
    const err = toCaptainError(e);
    printError(io, err, globals.json);
    return err.exitCode;
  }
}

async function run(io: Io, globals: GlobalOpts, words: string[]): Promise<number> {
  const table = buildCommands(METHODS);
  const local = [
    ...BUILTIN,
    ...LOCAL_COMMANDS.map((l) => ({ path: l.path, summary: l.summary, usage: l.usage })),
  ];
  const [first, ...after] = words;

  if (first === undefined || first === 'help') {
    const sub = first === undefined ? [] : after;
    if (globals.json) printResult(io, helpIndex(table, local), true);
    else io.stdout(`${helpText(table, local, sub)}\n`);
    return 0;
  }

  if (first === 'schema') {
    printResult(io, schemaOf(METHODS, after[0]), true);
    return 0;
  }

  const localCmd = LOCAL_COMMANDS.find((l) => l.path.every((p, i) => words[i] === p));
  if (localCmd) {
    // Before run: `capi daemon install --help` used to install the LaunchAgent (Mac mini, 12/15).
    if (globals.help) {
      io.stdout(`${localCmd.summary}\n\nUsage: ${localCmd.usage}\n`);
      return 0;
    }
    return localCmd.run(words.slice(localCmd.path.length), io, globals);
  }

  let method: MethodDef;
  let rest: string[];
  if (first === 'call') {
    const name = after[0];
    if (name === undefined || !isMethodName(name)) {
      throw new CaptainError(
        'usage',
        `unknown method ${name ?? '(none)'}`,
        'list methods with `capi schema --json`',
      );
    }
    method = METHODS[name];
    rest = after.slice(1);
  } else {
    const exact = table.match(words);
    const guessed = exact === null ? table.guess(words) : null;
    if (guessed !== null) {
      // On stderr: a --json caller's stdout stays one envelope, and the agent learns the real name.
      // The argument order too: `addDep b a` read as "b depends on a" was recorded backwards (Mac
      // mini 12/17), so the note spells out what each position meant.
      const { method: m, path } = guessed.command;
      const pos = (m.cli.positional ?? []).map((k: string) => `<${k}>`).join(' ');
      io.stderr(
        `note: \`capi ${words.slice(0, 2).join(' ')}\` is \`capi ${[...path, pos].join(' ').trim()}\`; ran that.\n`,
      );
    }
    const hit = exact ?? guessed;
    if (!hit) {
      const near = table.under([first]);
      if (near.length > 0 && globals.help) {
        io.stdout(`${helpText(table, local, [first])}\n`);
        return 0;
      }
      throw new CaptainError(
        'usage',
        `unknown command: capi ${words
          .filter((w) => !w.startsWith('-'))
          .slice(0, 2)
          .join(' ')}`,
        near.length > 0
          ? `${first} commands: ${near.map((c) => c.path.slice(1).join(' ')).join(', ')}`
          : 'run `capi help` for the list of commands',
      );
    }
    method = hit.command.method;
    rest = hit.rest;
    if (globals.help) {
      io.stdout(`${commandHelp(method, hit.command.path)}\n`);
      return 0;
    }
  }

  const params = validateParams(method, parseParams(method, rest, globals, io));

  if (globals.dryRun && !method.mutates) {
    throw new CaptainError(
      'usage',
      `--dry-run applies only to commands that change state; ${method.name} does not`,
    );
  }
  if (globals.idempotencyKey !== undefined && !method.mutates) {
    throw new CaptainError('usage', `--idempotency-key applies only to commands that change state`);
  }
  if (method.destructive && !globals.yes && !globals.dryRun) {
    throw new CaptainError(
      'confirm_required',
      `${method.name} is destructive and needs --yes`,
      'preview with --dry-run first, then repeat with --yes',
    );
  }

  const opts: CallOptions = {
    ...(globals.dryRun ? { dryRun: true } : {}),
    ...(globals.idempotencyKey === undefined ? {} : { idempotencyKey: globals.idempotencyKey }),
    ...(method.destructive && globals.yes ? { confirmed: true } : {}),
  };
  const conn = await (io.connect ?? defaultConnect)({
    socketPath: socketPath(io.env),
    buildHash: buildHash(io.env),
    clientVersion: buildHash(io.env),
    credential: credential(io.env, (p) => io.readFile(p)),
  });
  try {
    const result = await conn.call(method.name, params, opts);
    printResult(io, result, globals.json, globals.fields);
    const next = globals.dryRun ? null : nextStep(method.name, result);
    if (next !== null) io.stderr(next);
    return exitCodeForResult(result);
  } finally {
    conn.close();
  }
}

/**
 * A wait that timed out is a normal result with a cursor, not an error, but it still exits 8 so a
 * shell loop can tell it apart from "condition met" (§10.3).
 */
function exitCodeForResult(result: unknown): number {
  if (
    typeof result === 'object' &&
    result !== null &&
    'outcome' in result &&
    result.outcome === 'timeout'
  ) {
    return 8;
  }
  return 0;
}
