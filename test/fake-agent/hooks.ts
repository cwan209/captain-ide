import { spawn } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { z } from 'zod';

/**
 * Hooks as Claude Code runs them: commands from the `--settings` file, payload as JSON on stdin,
 * matcher applied to the tool name for tool events, every matching hook run (spike §5).
 */

const HookCommandSchema = z.looseObject({
  type: z.literal('command'),
  command: z.string(),
  timeout: z.number().positive().optional(),
});
const HookGroupSchema = z.looseObject({
  matcher: z.string().optional(),
  hooks: z.array(HookCommandSchema),
});
const SettingsSchema = z.looseObject({
  hooks: z.record(z.string(), z.array(HookGroupSchema)).optional(),
  statusLine: z.looseObject({ type: z.literal('command'), command: z.string() }).optional(),
});
export type Settings = z.infer<typeof SettingsSchema>;

/** `--settings` takes a file path or inline JSON, as in Claude. */
export function loadSettings(arg: string | null): Settings {
  if (arg === null) return {};
  const text = arg.trimStart().startsWith('{') ? arg : readFileSync(arg, 'utf8');
  return SettingsSchema.parse(JSON.parse(text));
}

const TOOL_EVENTS = new Set([
  'PreToolUse',
  'PostToolUse',
  'PostToolUseFailure',
  'PermissionRequest',
]);

export function commandsFor(
  settings: Settings,
  event: string,
  toolName?: string,
): { command: string; timeoutMs: number }[] {
  const groups = settings.hooks?.[event] ?? [];
  return groups
    .filter((g) => {
      if (
        !TOOL_EVENTS.has(event) ||
        g.matcher === undefined ||
        g.matcher === '' ||
        g.matcher === '*'
      )
        return true;
      return toolName !== undefined && new RegExp(`^(?:${g.matcher})$`).test(toolName);
    })
    .flatMap((g) =>
      g.hooks.map((h) => ({ command: h.command, timeoutMs: (h.timeout ?? 60) * 1000 })),
    );
}

export interface HookResult {
  command: string;
  exitCode: number | null;
  stdout: string;
  stderr: string;
  timedOut: boolean;
}

export function runHook(
  command: string,
  payload: unknown,
  opts: {
    cwd: string;
    env: NodeJS.ProcessEnv;
    timeoutMs: number;
    kill?: AbortSignal;
    /** Called with the hook's process group as soon as it starts. */
    onStart?: (group: number) => void;
    /**
     * The agent log: the hook's shell writes its own group there before it runs the command. An
     * agent killed between forking the hook and `onStart` never logs it, and that hook then
     * outlives everything that could name it.
     */
    logTo?: string | null;
  },
): Promise<HookResult> {
  return new Promise((resolve) => {
    // Its own process group, so a kill reaches `capi` under the shell, as Claude's kill does.
    const script = opts.logTo
      ? `printf '{"ts":0,"pid":%s,"t":"hook_group","group":%s}\\n' "$PPID" "$$" >> "$FAKE_AGENT_HOOK_LOG"; ${command}`
      : command;
    const child = spawn('sh', ['-c', script], {
      cwd: opts.cwd,
      env: opts.logTo ? { ...opts.env, FAKE_AGENT_HOOK_LOG: opts.logTo } : opts.env,
      stdio: ['pipe', 'pipe', 'pipe'],
      detached: true,
    });
    if (child.pid !== undefined) opts.onStart?.(child.pid);
    const killGroup = () => {
      try {
        if (child.pid !== undefined) process.kill(-child.pid, 'SIGKILL');
      } catch {
        /* already gone */
      }
    };
    opts.kill?.addEventListener('abort', killGroup, { once: true });
    let stdout = '';
    let stderr = '';
    let timedOut = false;
    const timer = setTimeout(() => {
      timedOut = true;
      child.kill('SIGKILL');
    }, opts.timeoutMs);
    child.stdout.on('data', (c: Buffer) => (stdout += c.toString()));
    child.stderr.on('data', (c: Buffer) => (stderr += c.toString()));
    child.on('error', (e) => {
      stderr += String(e);
    });
    child.on('close', (code) => {
      clearTimeout(timer);
      opts.kill?.removeEventListener('abort', killGroup);
      resolve({ command, exitCode: code, stdout, stderr, timedOut });
    });
    child.stdin.on('error', () => undefined);
    child.stdin.end(JSON.stringify(payload));
  });
}
