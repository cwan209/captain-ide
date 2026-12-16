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
  return out;
}
