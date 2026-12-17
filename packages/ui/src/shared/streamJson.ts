import { shortId, type Run } from '@captain/protocol';
import { z } from 'zod';

/**
 * Headless runs (a verifier, a plan checker) are `claude -p --output-format stream-json`: their
 * log is one JSON event per line, not a terminal. Shown raw it is unreadable (M4 final check, 12/17),
 * so they read as a transcript instead. The log is untrusted agent output (§10.5): parsed as
 * unknown, rendered as text only. Mirrors the TUI's `^b r` view (tui/src/raw.ts); ui may not
 * depend on tui, so the few rules live here too.
 */

const Block = z.looseObject({
  type: z.string(),
  id: z.string().optional(),
  tool_use_id: z.string().optional(),
  text: z.string().optional(),
  name: z.string().optional(),
  input: z.unknown().optional(),
  content: z.unknown().optional(),
  is_error: z.boolean().optional(),
});
const Event = z.looseObject({
  type: z.string(),
  subtype: z.string().optional(),
  model: z.string().optional(),
  message: z.looseObject({ content: z.union([z.string(), z.array(Block)]) }).optional(),
  is_error: z.boolean().optional(),
  total_cost_usd: z.number().optional(),
  duration_ms: z.number().optional(),
  num_turns: z.number().optional(),
});

export type TranscriptItem =
  | { kind: 'start'; text: string }
  | { kind: 'text'; text: string }
  | { kind: 'tool'; name: string; summary: string }
  | { kind: 'result'; tool: string; text: string; error: boolean }
  | { kind: 'end'; text: string; error: boolean }
  /** A line that is not an event (stderr, a crash message): kept, as it often says what went wrong. */
  | { kind: 'other'; text: string };

/** Where a role is headless unless opened in a terminal (adapters' launch plan). */
export function maybeHeadless(run: Pick<Run, 'role'>): boolean {
  return run.role === 'verifier' || run.role === 'captain';
}

const lines = (log: string) => log.split(/\r?\n/).filter((l) => l.trim() !== '');

function event(line: string): z.infer<typeof Event> | null {
  let data: unknown;
  try {
    data = JSON.parse(line);
  } catch {
    return null;
  }
  const p = Event.safeParse(data);
  return p.success ? p.data : null;
}

/**
 * `true` when the log is stream-json, `false` when it is a terminal's, `null` while it is still
 * empty. Its first line decides, as Claude Code writes its init event before anything else; most
 * of the rest must parse too, so a terminal that happens to print one JSON line is not mistaken.
 */
export function isStreamJson(log: string): boolean | null {
  const all = lines(log);
  const first = all[0];
  if (first === undefined) return null;
  if (event(first) === null) return false;
  const parsed = all.filter((l) => event(l) !== null).length;
  return parsed >= all.length * 0.8;
}

const MAX = 600;

function clip(s: string, max = MAX): string {
  const t = s.trim();
  return t.length > max ? `${t.slice(0, max)}…` : t;
}

function str(v: unknown): string {
  if (typeof v === 'string') return v;
  if (v === undefined || v === null) return '';
  try {
    return JSON.stringify(v);
  } catch {
    return '(unprintable)';
  }
}

const Input = z.looseObject({
  command: z.string().optional(),
  file_path: z.string().optional(),
  path: z.string().optional(),
  pattern: z.string().optional(),
  url: z.string().optional(),
  description: z.string().optional(),
});

/** The one argument that says what a tool call does; the full input only when none fits. */
function toolSummary(input: unknown): string {
  const p = Input.safeParse(input);
  if (p.success) {
    const i = p.data;
    const one = i.command ?? i.file_path ?? i.pattern ?? i.path ?? i.url ?? i.description;
    if (one !== undefined) return clip(one, 300);
  }
  return clip(str(input), 300);
}

const ResultText = z.array(z.looseObject({ type: z.string(), text: z.string().optional() }));

function resultText(content: unknown): string {
  if (typeof content === 'string') return content;
  const p = ResultText.safeParse(content);
  if (p.success) return p.data.map((b) => b.text ?? `[${b.type}]`).join('\n');
  return str(content);
}

/** The readable part of a stream-json log, in order. Hook and other system chatter is left out. */
export function transcript(log: string): TranscriptItem[] {
  const out: TranscriptItem[] = [];
  const toolNames = new Map<string, string>();
  for (const line of lines(log)) {
    const ev = event(line);
    if (ev === null) {
      out.push({ kind: 'other', text: clip(line) });
      continue;
    }
    const content = ev.message?.content;
    const blocks =
      typeof content === 'string' ? [{ type: 'text', text: content }] : (content ?? []);
    switch (ev.type) {
      case 'system':
        if (ev.subtype === 'init')
          out.push({ kind: 'start', text: `Session started${ev.model ? ` · ${ev.model}` : ''}` });
        break;
      case 'assistant':
        for (const b of blocks) {
          if (b.type === 'text' && b.text !== undefined && b.text.trim() !== '')
            out.push({ kind: 'text', text: b.text.trim() });
          else if (b.type === 'tool_use') {
            const name = 'name' in b && b.name !== undefined ? b.name : '?';
            if ('id' in b && b.id !== undefined) toolNames.set(b.id, name);
            out.push({ kind: 'tool', name, summary: toolSummary('input' in b ? b.input : '') });
          }
        }
        break;
      case 'user':
        for (const b of blocks) {
          if (b.type !== 'tool_result') continue;
          const id = 'tool_use_id' in b ? b.tool_use_id : undefined;
          out.push({
            kind: 'result',
            tool: (id === undefined ? undefined : toolNames.get(id)) ?? 'tool',
            text: clip(resultText('content' in b ? b.content : '')),
            error: 'is_error' in b && b.is_error === true,
          });
        }
        break;
      case 'result': {
        const error =
          ev.is_error === true || (ev.subtype !== undefined && ev.subtype !== 'success');
        const parts = [
          error ? `Turn ended with an error${ev.subtype ? ` (${ev.subtype})` : ''}` : 'Turn done',
          ev.duration_ms === undefined ? '' : `${(ev.duration_ms / 1000).toFixed(1)} s`,
          ev.num_turns === undefined ? '' : `${String(ev.num_turns)} turns`,
          ev.total_cost_usd === undefined ? '' : `$${ev.total_cost_usd.toFixed(4)}`,
        ].filter((p) => p !== '');
        out.push({ kind: 'end', text: parts.join(' · '), error });
        break;
      }
    }
  }
  return out;
}

const PLAN_CHECK = /^note: plan check .*\brun (r_[0-9a-f]{8})\b/;

/**
 * Runs the task's event log names as plan checkers (the daemon notes "plan check started (…, run
 * r_…)" on the task): they run with the verifier role, so the role alone does not tell them apart.
 */
export function planCheckRuns(
  history: readonly { text: string }[],
  runs: readonly { id: string }[],
): Set<string> {
  const named = new Set<string>();
  for (const h of history) {
    const m = PLAN_CHECK.exec(h.text);
    if (m?.[1] !== undefined) named.add(m[1]);
  }
  return new Set(runs.filter((r) => named.has(shortId(r.id))).map((r) => r.id));
}
