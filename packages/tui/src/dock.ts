import type { CaptainMessage, Origin } from '@captain/protocol';

/**
 * The Captain chat as lines, by the same fixed rules as the web dock (ui captain-dock/turns.ts):
 * the person's turns are expanded with tool calls folded to one line; a turn an agent or the
 * daemon started folds to one dim line; `captain_say` is always shown. Kept in step by hand: the
 * TUI may not import ui (it is DOM code).
 */
export type ChatLine =
  | { kind: 'you' | 'captain'; text: string }
  | { kind: 'tools'; count: number; failed: number; last: string }
  | { kind: 'folded'; text: string }
  | { kind: 'note'; text: string };

function originOf(rows: readonly CaptainMessage[]): Origin {
  return (rows.find((r) => r.kind === 'user_text') ?? rows[0])?.origin ?? 'system';
}

const firstLine = (s: string): string => (s.split('\n')[0] ?? '').slice(0, 160);

/** The newest tool call of a fold, on one line; an MCP tool reads as connector: tool. */
function lastCall(rows: readonly CaptainMessage[]): string {
  return firstLine(rows.at(-1)?.body ?? '').replace(/^mcp__([a-z0-9-]+)__/, '$1: ');
}

export function chatLines(messages: readonly CaptainMessage[]): ChatLine[] {
  const turns = new Map<string, CaptainMessage[]>();
  for (const m of messages) {
    const t = turns.get(m.turnId);
    if (t) t.push(m);
    else turns.set(m.turnId, [m]);
  }
  const out: ChatLine[] = [];
  for (const rows of turns.values()) {
    const origin = originOf(rows);
    const says = rows.filter((r) => r.origin === 'captain_say');
    const rest = rows.filter((r) => r.origin !== 'captain_say');
    if (origin === 'user') {
      let tools: CaptainMessage[] = [];
      const flush = (): void => {
        if (tools.length === 0) return;
        out.push({
          kind: 'tools',
          count: tools.length,
          failed: tools.filter((t) => t.ok === false).length,
          last: lastCall(tools),
        });
        tools = [];
      };
      for (const r of rest) {
        if (r.kind === 'tool_call') {
          tools.push(r);
          continue;
        }
        flush();
        if (r.kind === 'event') out.push({ kind: 'note', text: r.body });
        else out.push({ kind: r.kind === 'user_text' ? 'you' : 'captain', text: r.body });
      }
      flush();
    } else if (rest.length > 0 && rest.every((r) => r.kind === 'event' && r.origin === 'system')) {
      for (const r of rest) out.push({ kind: 'note', text: r.body });
    } else if (rest.length > 0 && origin !== 'captain_say') {
      const input = rest.find((r) => r.kind === 'user_text');
      const actions = rest.filter((r) => r.kind === 'tool_call').length;
      out.push({
        kind: 'folded',
        text: `${input === undefined ? 'Captain on its own' : firstLine(input.body)}${
          actions === 0 ? '' : ` · ${actions} command${actions === 1 ? '' : 's'}`
        }`,
      });
    }
    for (const r of says) out.push({ kind: 'captain', text: r.body });
  }
  return compactSystem(out);
}

/** Ids mean nothing to a person (the UI shows names, not ids): drop them from system lines. */
export function stripIds(text: string): string {
  return text
    .replace(/\b[a-z]_[0-9a-f]{8,}\b,?\s*/g, '')
    .replace(/\(\s*\)/g, '')
    .replace(/\s{2,}/g, ' ')
    .trim();
}

/**
 * What a daemon/system line is about, so a run of them reads as counts instead of a wall. Each
 * restart and each checkpoint writes two lines; only the first of the pair counts.
 */
function systemKind(l: ChatLine): { label: string; counts: boolean } | null {
  if (l.kind !== 'note' && l.kind !== 'folded') return null;
  if (/resumed its session|^Captain started/.test(l.text)) return { label: '重启', counts: true };
  if (l.text.startsWith('Resumed after the daemon restarted'))
    return { label: '重启', counts: false };
  if (l.text.startsWith('Checkpoint time')) return { label: '换新会话', counts: true };
  if (l.text.startsWith('Continue from the checkpoint'))
    return { label: '换新会话', counts: false };
  return { label: '其他', counts: true };
}

/**
 * Consecutive system lines (restarts, resumes, checkpoint rotations) fold into one line with
 * counts: a daemon that restarts hourly otherwise buries the conversation (seen on the Mac mini).
 * A lone line stays as it was, minus ids.
 */
function compactSystem(lines: readonly ChatLine[]): ChatLine[] {
  const out: ChatLine[] = [];
  let run: ChatLine[] = [];
  const flush = (): void => {
    const only = run[0];
    if (run.length === 1 && only && (only.kind === 'note' || only.kind === 'folded'))
      out.push({ kind: only.kind, text: stripIds(only.text) });
    else if (run.length > 1) {
      const counts = new Map<string, number>();
      for (const l of run) {
        const k = systemKind(l);
        if (k) counts.set(k.label, (counts.get(k.label) ?? 0) + (k.counts ? 1 : 0));
      }
      const parts = [...counts].filter(([, n]) => n > 0).map(([k, n]) => `${k} ×${String(n)}`);
      out.push({ kind: 'note', text: `后台：${parts.join(' · ')}` });
    }
    run = [];
  };
  for (const l of lines) {
    if (systemKind(l) === null) {
      flush();
      out.push(l);
    } else run.push(l);
  }
  flush();
  return out;
}
