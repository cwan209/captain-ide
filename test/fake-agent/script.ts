import { parse as parseYaml } from 'yaml';
import { z } from 'zod';

/**
 * The fake agent's script (§17.3): what a Claude Code session would do, without an LLM. Steps run
 * in order; when they run out the agent sits idle at its prompt like a real session (`end: idle`)
 * or exits (`end: exit`).
 */

const Duration = z.union([z.number().nonnegative(), z.string().regex(/^\d+(\.\d+)?(ms|s|m|h)$/)]);
export type Duration = z.infer<typeof Duration>;

const Payload = z.record(z.string(), z.unknown());

export type Step =
  | { print: string }
  | { draft: string }
  | { screen: string }
  | { sleep: Duration }
  | { emit: { hook: string; payload?: Record<string, unknown> | undefined } }
  | {
      tool: {
        name: string;
        input?: Record<string, unknown> | undefined;
        run?: string | undefined;
        response?: unknown;
      };
    }
  | { sh: string }
  | { stop: string }
  | { wait_input: { contains?: string | undefined; timeout?: Duration | undefined } }
  | { branch: { cases: { contains: string; steps: Step[] }[]; default?: Step[] | undefined } }
  | { repeat: { times?: number | undefined; steps: Step[] } }
  | { permission: { tool: string; input?: Record<string, unknown> | undefined } }
  | { trust_dialog: Record<string, never> | null }
  | { lsp_dialog: Record<string, never> | null }
  | { spawn_detached: string }
  | { git: { commit: string; add?: string | undefined; push?: boolean | undefined } }
  | { spend: number }
  | { exit: number }
  | { crash: { signal?: string | undefined; code?: number | undefined } };

const StepSchema: z.ZodType<Step> = z.lazy(() =>
  z.union([
    z.strictObject({ print: z.string() }),
    z.strictObject({ draft: z.string() }),
    z.strictObject({ screen: z.string() }),
    z.strictObject({ sleep: Duration }),
    z.strictObject({ emit: z.strictObject({ hook: z.string(), payload: Payload.optional() }) }),
    z.strictObject({
      tool: z.strictObject({
        name: z.string(),
        input: Payload.optional(),
        run: z.string().optional(),
        response: z.unknown().optional(),
      }),
    }),
    z.strictObject({ sh: z.string() }),
    z.strictObject({ stop: z.string() }),
    z.strictObject({
      wait_input: z.strictObject({ contains: z.string().optional(), timeout: Duration.optional() }),
    }),
    z.strictObject({
      branch: z.strictObject({
        cases: z.array(z.strictObject({ contains: z.string(), steps: z.array(StepSchema) })),
        default: z.array(StepSchema).optional(),
      }),
    }),
    z.strictObject({
      repeat: z.strictObject({ times: z.int().positive().optional(), steps: z.array(StepSchema) }),
    }),
    z.strictObject({
      permission: z.strictObject({ tool: z.string(), input: Payload.optional() }),
    }),
    z.strictObject({ trust_dialog: z.union([z.strictObject({}), z.null()]) }),
    z.strictObject({ lsp_dialog: z.union([z.strictObject({}), z.null()]) }),
    z.strictObject({ spawn_detached: z.string() }),
    z.strictObject({
      git: z.strictObject({
        commit: z.string(),
        add: z.string().optional(),
        push: z.boolean().optional(),
      }),
    }),
    z.strictObject({ spend: z.number().nonnegative() }),
    z.strictObject({ exit: z.int().min(0).max(255) }),
    z.strictObject({
      crash: z.strictObject({ signal: z.string().optional(), code: z.int().optional() }),
    }),
  ]),
);

export const ScriptSchema = z.strictObject({
  /** Shown when waiting for input. Claude's adapter detects the prompt from the screen. */
  prompt: z.string().default('> '),
  /** Emit SessionStart, UserPromptSubmit and SessionEnd on their own, like Claude does. */
  auto_hooks: z.boolean().default(true),
  /** After the last step: keep answering input with an empty turn, or exit. */
  end: z.enum(['idle', 'exit']).default('idle'),
  /** Claude exits on SIGHUP; `ignore` models an agent that survives a closed terminal. */
  on_sighup: z.enum(['exit', 'ignore']).default('exit'),
  /** Idle answer to every message after the steps; `{input}` is replaced by the message. */
  reply: z.string().default('ok'),
  /** Headless: cost added per turn to the cumulative `total_cost_usd` of each result. */
  turn_cost_usd: z.number().nonnegative().default(0.002),
  /**
   * While starting (before SessionStart), for this long: once ~/.claude.json changes, write back
   * the copy read at start, as a starting Claude did (#149). Needs FAKE_AGENT_TRUST=1.
   */
  stale_write_ms: z.number().nonnegative().default(0),
  /**
   * The same, for this long after SessionStart: Claude 2.1.351's write-back came 23 ms after its
   * SessionStart hook and undid the next run's trust entry (Mac mini 12/17).
   */
  stale_write_after_start_ms: z.number().nonnegative().default(0),
  /**
   * The first start in a directory finds its trust entry gone, as when another running Claude
   * wrote back a stale ~/.claude.json (#173). Needs FAKE_AGENT_TRUST=1.
   */
  trust_lost_first_start: z.boolean().default(false),
  /** How long the session takes to come up before SessionStart, as a loaded machine's does. */
  session_start_delay_ms: z.number().nonnegative().default(0),
  /**
   * Interactive: read keys as Claude's input box does (2.1.354, Mac mini 12/22). Esc stops the
   * turn and, with nothing put out yet, gives the message back in the box; Up pulls the queued
   * messages back into it; Ctrl-U empties it. A `repeat` goes on after a stopped turn.
   */
  raw_keys: z.boolean().default(false),
  /**
   * Any other --model fails every turn as Claude does with a model it cannot use (Mac mini 12/22):
   * the error is shown, StopFailure fires, and the session waits at its prompt.
   */
  known_models: z.array(z.string()).optional(),
  steps: z.array(StepSchema).default([]),
});
export type Script = z.infer<typeof ScriptSchema>;

export function parseScript(text: string, source: string): Script {
  const raw: unknown = parseYaml(text);
  // A bare list is the common case: just the steps.
  const parsed = ScriptSchema.safeParse(Array.isArray(raw) ? { steps: raw } : (raw ?? {}));
  if (parsed.success) return parsed.data;
  throw new Error(`fake-agent: invalid script ${source}:\n${z.prettifyError(parsed.error)}`);
}

const UNITS: Readonly<Record<string, number>> = { ms: 1, s: 1000, m: 60_000, h: 3_600_000 };

export function durationMs(d: Duration): number {
  if (typeof d === 'number') return d;
  const m = /^(\d+(?:\.\d+)?)(ms|s|m|h)$/.exec(d);
  return m ? Number(m[1]) * (UNITS[m[2] ?? 'ms'] ?? 1) : 0;
}
