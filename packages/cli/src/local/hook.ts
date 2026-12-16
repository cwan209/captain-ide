import { spawn } from 'node:child_process';
import { appendFile, mkdir, readFile } from 'node:fs/promises';
import { connect } from 'node:net';
import { homedir } from 'node:os';
import { join, resolve } from 'node:path';
import { FrameDecoder, PROTOCOL_VERSION, encodeFrame } from '@captain/protocol';

/**
 * `capi hook <event>`: the command every Claude hook runs (§8.2). Reads the payload from stdin and
 * delivers it as run.signal. It must be fast and never fail the agent: 1 s budget, and when the
 * daemon is unreachable (restarting, upgrading) the signal goes to the spool and is replayed on
 * startup (§7.2). Exit code is always 0 and nothing is printed for hooks, because some hooks' stdout
 * becomes part of the agent's context; the one exception is a permission decision the person made
 * in Captain, which PermissionRequest prints in the agent's format (§8.2).
 *
 * `capi hook statusline` is the exception: it must print a status line. It prints the user's own
 * statusLine command output, so Captain's statusLine is invisible to the person.
 */

const BUDGET_MS = 1000;
/**
 * PermissionRequest waits for the person's decision in Captain (§8.2). The daemon gives up first
 * (5 min by default); this only bounds a daemon that hangs. Below the 600 s hook timeout in the
 * per-run settings, so Claude never sees our hook as failed.
 */
const APPROVAL_BUDGET_MS = 590_000;
const WAITS_FOR_REPLY: ReadonlySet<string> = new Set(['PermissionRequest']);

export interface HookEnv {
  runId: string | undefined;
  token: string | undefined;
  socketPath: string;
  spoolDir: string;
  recordDir: string | undefined;
  home: string;
}

const nonEmpty = (v: string | undefined) => (v === '' ? undefined : v);

export function hookEnv(env: NodeJS.ProcessEnv = process.env): HookEnv {
  const home = resolve(env['CAPTAIN_HOME'] ?? join(homedir(), '.captain'));
  return {
    runId: nonEmpty(env['CAPTAIN_RUN_ID']),
    token: nonEmpty(env['CAPTAIN_RUN_TOKEN']),
    socketPath: env['CAPTAIN_SOCK'] ?? join(home, 'captaind.sock'),
    spoolDir: join(home, 'spool'),
    recordDir: env['CAPTAIN_RECORD_FIXTURES'] === '1' ? join(home, 'fixtures') : undefined,
    home: env['HOME'] ?? homedir(),
  };
}

async function readStdin(stream: NodeJS.ReadableStream, limitMs: number): Promise<string> {
  const chunks: Buffer[] = [];
  return new Promise((done) => {
    const finish = () => {
      clearTimeout(timer);
      done(Buffer.concat(chunks).toString('utf8'));
    };
    const timer = setTimeout(finish, limitMs);
    stream.on('data', (c: Buffer | string) =>
      chunks.push(typeof c === 'string' ? Buffer.from(c) : c),
    );
    stream.once('end', finish);
    stream.once('error', finish);
  });
}

type Delivery = 'delivered' | 'unreachable' | 'refused';

export interface DeliveryResult {
  delivery: Delivery;
  /** Text the daemon asks the hook to print for the agent (a permission decision). */
  reply?: string;
}

/** hello + one run.signal request on a fresh connection. */
export function deliverSignal(
  env: HookEnv,
  event: string,
  payload: unknown,
  at: string,
  timeoutMs = BUDGET_MS,
): Promise<DeliveryResult> {
  return new Promise((done) => {
    let settled = false;
    const sock = connect(env.socketPath);
    const dec = new FrameDecoder();
    const finish = (d: Delivery, reply?: string) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      sock.destroy();
      done(reply === undefined ? { delivery: d } : { delivery: d, reply });
    };
    const timer = setTimeout(() => {
      finish('unreachable');
    }, timeoutMs);
    sock.once('error', () => {
      finish('unreachable');
    });
    sock.once('connect', () => {
      sock.write(
        encodeFrame({
          t: 'hello',
          protocol: PROTOCOL_VERSION,
          buildHash: process.env['CAPTAIN_BUILD_HASH'] ?? 'dev',
          client: { kind: 'hook', version: PROTOCOL_VERSION },
          credential: { kind: 'run', runId: env.runId, token: env.token },
          mode: 'control',
        }),
      );
      sock.write(
        encodeFrame({ t: 'req', id: 1, method: 'run.signal', params: { event, payload, at } }),
      );
    });
    sock.on('data', (chunk: Buffer) => {
      let frames: unknown[];
      try {
        frames = dec.push(chunk);
      } catch {
        finish('refused');
        return;
      }
      for (const f of frames) {
        const frame = typeof f === 'object' && f !== null ? (f as Record<string, unknown>) : {};
        if (frame['t'] === 'reject') {
          const code = (frame['error'] as { code?: unknown } | undefined)?.code;
          // A daemon that is up but rejects us (bad token, version) won't accept a replay either.
          finish(code === 'daemon_unavailable' ? 'unreachable' : 'refused');
          return;
        }
        if (frame['t'] === 'res') {
          if (frame['ok'] === true) {
            const result = frame['result'];
            const reply =
              typeof result === 'object' && result !== null
                ? (result as Record<string, unknown>)['reply']
                : undefined;
            finish('delivered', typeof reply === 'string' ? reply : undefined);
          } else {
            const code = (frame['error'] as { code?: unknown } | undefined)?.code;
            finish(code === 'daemon_unavailable' ? 'unreachable' : 'refused');
          }
          return;
        }
      }
    });
  });
}

export async function spool(
  env: HookEnv,
  event: string,
  payload: unknown,
  at: string,
): Promise<void> {
  if (env.runId === undefined) return;
  await mkdir(env.spoolDir, { recursive: true, mode: 0o700 });
  // One appendFile per line: small writes to an O_APPEND file don't interleave between hooks.
  await appendFile(
    join(env.spoolDir, `${env.runId}.jsonl`),
    `${JSON.stringify({ runId: env.runId, event, payload, at })}\n`,
    {
      mode: 0o600,
    },
  );
}

/** The user's own statusLine command from ~/.claude/settings.json, if any (read-only). */
async function userStatusLine(home: string): Promise<string | null> {
  try {
    const settings: unknown = JSON.parse(
      await readFile(join(home, '.claude', 'settings.json'), 'utf8'),
    );
    const sl =
      typeof settings === 'object' && settings !== null
        ? (settings as Record<string, unknown>)['statusLine']
        : undefined;
    const cmd =
      typeof sl === 'object' && sl !== null
        ? (sl as Record<string, unknown>)['command']
        : undefined;
    return typeof cmd === 'string' && cmd !== '' && !cmd.includes(' hook statusline') ? cmd : null;
  } catch {
    return null;
  }
}

function runUserStatusLine(cmd: string, input: string, timeoutMs: number): Promise<string> {
  return new Promise((done) => {
    const child = spawn('/bin/sh', ['-c', cmd], { stdio: ['pipe', 'pipe', 'ignore'] });
    let out = '';
    const timer = setTimeout(() => {
      child.kill('SIGKILL');
    }, timeoutMs);
    child.stdout.setEncoding('utf8');
    child.stdout.on('data', (c: string) => (out += c));
    child.on('error', () => {
      clearTimeout(timer);
      done('');
    });
    child.on('close', () => {
      clearTimeout(timer);
      done(out);
    });
    child.stdin.on('error', () => undefined);
    child.stdin.end(input);
  });
}

/**
 * PreToolUse for Bash: only a command Claude wants to run outside the sandbox matters. Agents'
 * Bash is allowed by a rule that would approve that too, so it goes to Needs you as a permission
 * request (Luke 12/16: "don't just fail, ask me") and the person's decision is printed in
 * PreToolUse's format. Anything else prints nothing and Claude's own rules decide.
 */
async function preToolUse(
  env: HookEnv,
  payload: unknown,
  at: string,
  out: (s: string) => void,
): Promise<void> {
  const p =
    typeof payload === 'object' && payload !== null ? (payload as Record<string, unknown>) : {};
  const input =
    typeof p['tool_input'] === 'object' && p['tool_input'] !== null
      ? (p['tool_input'] as Record<string, unknown>)
      : {};
  if (p['tool_name'] !== 'Bash' || input['dangerouslyDisableSandbox'] !== true) return;
  const d = await deliverSignal(env, 'PermissionRequest', payload, at, APPROVAL_BUDGET_MS);
  out(
    JSON.stringify({ hookSpecificOutput: { hookEventName: 'PreToolUse', ...decisionOf(d.reply) } }),
  );
}

/** A PermissionRequest reply turned into PreToolUse fields; no reply falls back to Claude's own ask. */
export function decisionOf(reply: string | undefined): {
  permissionDecision: 'allow' | 'deny' | 'ask';
  permissionDecisionReason?: string;
} {
  let decision: Record<string, unknown> = {};
  try {
    const parsed: unknown = reply === undefined ? null : JSON.parse(reply);
    const hso =
      typeof parsed === 'object' && parsed !== null
        ? (parsed as Record<string, unknown>)['hookSpecificOutput']
        : undefined;
    const dec =
      typeof hso === 'object' && hso !== null
        ? (hso as Record<string, unknown>)['decision']
        : undefined;
    if (typeof dec === 'object' && dec !== null) decision = dec as Record<string, unknown>;
  } catch {
    /* not a decision */
  }
  if (decision['behavior'] === 'allow') {
    return { permissionDecision: 'allow', permissionDecisionReason: 'Approved in Captain.' };
  }
  if (decision['behavior'] === 'deny') {
    const msg = decision['message'];
    return {
      permissionDecision: 'deny',
      permissionDecisionReason: typeof msg === 'string' ? msg : 'Denied in Captain.',
    };
  }
  return {
    permissionDecision: 'ask',
    permissionDecisionReason: 'Runs outside the sandbox; Captain could not ask the person.',
  };
}

export async function runHook(
  argv: readonly string[],
  io: { stdin: NodeJS.ReadableStream; stdout: (s: string) => void } = {
    stdin: process.stdin,
    stdout: (s) => process.stdout.write(s),
  },
): Promise<number> {
  const [event] = argv;
  const env = hookEnv();
  const at = new Date().toISOString();
  const raw = await readStdin(io.stdin, BUDGET_MS);
  let payload: unknown = raw;
  try {
    payload = JSON.parse(raw);
  } catch {
    /* forwarded as text; the adapter decides */
  }
  if (event === undefined || env.runId === undefined || env.token === undefined) return 0;

  const work: Promise<unknown>[] = [];
  if (event === 'statusline') {
    work.push(
      userStatusLine(env.home).then(async (cmd) => {
        if (cmd !== null) io.stdout(await runUserStatusLine(cmd, raw, BUDGET_MS));
      }),
    );
  }
  if (env.recordDir !== undefined) {
    const dir = env.recordDir;
    work.push(
      mkdir(dir, { recursive: true, mode: 0o700 }).then(() =>
        appendFile(join(dir, `${event}.jsonl`), `${JSON.stringify(payload)}\n`, { mode: 0o600 }),
      ),
    );
  }
  if (event === 'PreToolUse') {
    work.push(preToolUse(env, payload, at, io.stdout));
    await Promise.allSettled(work);
    return 0;
  }
  const waits = WAITS_FOR_REPLY.has(event);
  work.push(
    deliverSignal(env, event, payload, at, waits ? APPROVAL_BUDGET_MS : BUDGET_MS).then(
      async (d) => {
        if (d.reply !== undefined) io.stdout(d.reply);
        // A request nobody can answer any more is not worth replaying: the agent has already
        // shown its own dialog, and a replayed ask would wait on a decision no hook can carry.
        else if (d.delivery === 'unreachable' && !waits) await spool(env, event, payload, at);
      },
    ),
  );
  await Promise.allSettled(work);
  return 0;
}
