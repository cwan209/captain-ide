import { spawn } from 'node:child_process';
import { z } from 'zod';
import type { StepResult } from './steps.ts';

export const VerdictSchema = z.object({
  steps: z.array(
    z.object({
      id: z.string(),
      verdict: z.enum(['pass', 'fail', 'unclear']),
      reason: z.string(),
    }),
  ),
  summary: z.string(),
});
export type Verdicts = z.infer<typeof VerdictSchema>;

const ResultSchema = z.object({
  result: z.string(),
  total_cost_usd: z.number().optional(),
  is_error: z.boolean().optional(),
});

/**
 * The verifier sees what a reviewer would: each step's intent, its expected outcome, the
 * screenshot and text evidence. It does not see the script, its selectors, or whether the script
 * thought the step passed, so it cannot simply agree with the test.
 */
export function verifierPrompt(steps: readonly StepResult[]): string {
  const lines = steps
    .filter((s) => s.status !== 'skip')
    .map((s) =>
      [
        `## ${s.id}`,
        `Journey: ${s.journey}`,
        `Action: ${s.title}`,
        `Expected: ${s.expect}`,
        s.screenshot === undefined ? 'Screenshot: none' : `Screenshot: ${s.screenshot}`,
        s.evidence === undefined ? '' : `Text evidence:\n\`\`\`\n${s.evidence}\n\`\`\``,
      ]
        .filter((l) => l !== '')
        .join('\n'),
    );
  return [
    'You are an independent reviewer of an end-to-end test of Captain, an IDE that runs coding agents.',
    'A script performed the steps below on a real machine and took a screenshot after each one.',
    'For every step, open its screenshot with the Read tool (files are in the current directory),',
    'read the text evidence, and judge ONLY from what you can see whether the expected outcome happened.',
    'Be strict: a spinner, an error line, an empty list, a "working" state that never ends, or text that',
    'does not match the expectation is a fail. If the screenshot does not show enough to tell, say unclear.',
    'Do not assume a step worked because a later step looks fine.',
    'Judge EVERY step listed below. A step with "Screenshot: none" is still in scope: judge it from',
    'its text evidence alone. Write your reasons in English.',
    '',
    'Answer with ONLY a JSON object, no prose around it:',
    '{"steps":[{"id":"<step id>","verdict":"pass|fail|unclear","reason":"<one sentence on what you saw>"}],"summary":"<one or two sentences>"}',
    '',
    ...lines,
  ].join('\n');
}

/** The first {...} block in the reply: models sometimes wrap JSON in a fence despite being asked. */
export function parseVerdicts(text: string): Verdicts {
  const start = text.indexOf('{');
  const end = text.lastIndexOf('}');
  if (start < 0 || end <= start) throw new Error(`verifier gave no JSON: ${text.slice(0, 300)}`);
  return VerdictSchema.parse(JSON.parse(text.slice(start, end + 1)));
}

export interface VerifyOutcome {
  verdicts: Verdicts | null;
  error?: string;
  costUsd?: number;
}

/**
 * Run a fresh `claude -p` in the report directory with only the Read tool, without the person's
 * settings, hooks or MCP servers. `env` is the run's own Claude config (CLAUDE_CONFIG_DIR and its
 * token) when it has one, so the verifier's session stays out of the person's ~/.claude too.
 */
export async function verify(
  reportDir: string,
  steps: readonly StepResult[],
  opts: { claude: string; model: string; timeoutMs: number; env?: Record<string, string> },
): Promise<VerifyOutcome> {
  const prompt = verifierPrompt(steps);
  const args = [
    '-p',
    '--model',
    opts.model,
    '--output-format',
    'json',
    '--tools',
    'Read',
    '--allowedTools',
    'Read',
    '--permission-mode',
    'dontAsk',
    '--setting-sources',
    'project',
    '--strict-mcp-config',
  ];
  const out = await new Promise<{ code: number | null; stdout: string; stderr: string }>(
    (resolve) => {
      const child = spawn(opts.claude, args, {
        cwd: reportDir,
        stdio: 'pipe',
        env: { ...process.env, ...opts.env },
      });
      let stdout = '';
      let stderr = '';
      child.stdout.on('data', (d: Buffer) => (stdout += d.toString()));
      child.stderr.on('data', (d: Buffer) => (stderr += d.toString()));
      const timer = setTimeout(() => child.kill('SIGTERM'), opts.timeoutMs);
      child.on('close', (code) => {
        clearTimeout(timer);
        resolve({ code, stdout, stderr });
      });
      child.on('error', (e) => {
        clearTimeout(timer);
        resolve({ code: -1, stdout, stderr: String(e) });
      });
      child.stdin.end(prompt);
    },
  );
  if (out.code !== 0) {
    return {
      verdicts: null,
      error: `claude exited ${String(out.code)}: ${out.stderr.slice(-500)}`,
    };
  }
  try {
    const res = ResultSchema.parse(JSON.parse(out.stdout));
    const verdicts = parseVerdicts(res.result);
    return res.total_cost_usd === undefined
      ? { verdicts }
      : { verdicts, costUsd: res.total_cost_usd };
  } catch (e) {
    return { verdicts: null, error: e instanceof Error ? e.message : String(e) };
  }
}

/** Steps the script and the verifier disagree on, or that the verifier could not confirm. */
export function disagreements(steps: readonly StepResult[], v: Verdicts): string[] {
  const out: string[] = [];
  for (const s of steps) {
    if (s.status === 'skip') continue;
    const got = v.steps.find((x) => x.id === s.id);
    if (got === undefined) out.push(`${s.id}: verifier gave no verdict`);
    else if (s.status === 'pass' && got.verdict !== 'pass')
      out.push(`${s.id}: script passed, verifier says ${got.verdict}: ${got.reason}`);
  }
  return out;
}
