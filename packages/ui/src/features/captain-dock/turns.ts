import type { CaptainMessage, Origin } from '@captain/protocol';

/**
 * What the dock draws, derived by fixed rules from the message rows (§11), never by asking a model:
 * - a person's turn shows their message and Captain's text as bubbles, tool calls folded to a line;
 * - a turn started by an agent or the daemon folds to one grey line;
 * - `captain_say` is always a bubble: it is Captain choosing to talk to the person;
 * - Captain's own lifecycle notes (started, resumed, stopped) are small centred lines.
 */
export type DockItem =
  | { kind: 'bubble'; key: string; who: 'you' | 'captain'; text: string; at: string; said: boolean }
  | { kind: 'tools'; key: string; rows: readonly CaptainMessage[]; failed: number }
  | {
      kind: 'folded';
      key: string;
      origin: Exclude<Origin, 'user' | 'captain_say'>;
      title: string;
      rows: readonly CaptainMessage[];
      at: string;
    }
  | { kind: 'note'; key: string; text: string; at: string };

interface Turn {
  id: string;
  rows: CaptainMessage[];
}

function turnsOf(messages: readonly CaptainMessage[]): Turn[] {
  const byId = new Map<string, Turn>();
  const order: Turn[] = [];
  for (const m of messages) {
    let t = byId.get(m.turnId);
    if (t === undefined) {
      t = { id: m.turnId, rows: [] };
      byId.set(m.turnId, t);
      order.push(t);
    }
    t.rows.push(m);
  }
  return order;
}

/** The origin that started a turn: its input's, else its first row's. */
function originOf(t: Turn): Origin {
  return (t.rows.find((r) => r.kind === 'user_text') ?? t.rows[0])?.origin ?? 'system';
}

const firstLine = (s: string) => (s.split('\n')[0] ?? '').slice(0, 160);

export function dockItems(messages: readonly CaptainMessage[], showAll: boolean): DockItem[] {
  const out: DockItem[] = [];
  for (const turn of turnsOf(messages)) {
    const origin = originOf(turn);
    const says = turn.rows.filter((r) => r.origin === 'captain_say');
    const rest = turn.rows.filter((r) => r.origin !== 'captain_say');

    if (origin === 'user' || showAll) {
      pushExpanded(out, rest);
    } else if (rest.length > 0 && rest.every((r) => r.kind === 'event' && r.origin === 'system')) {
      for (const r of rest) out.push({ kind: 'note', key: r.id, text: r.body, at: r.createdAt });
    } else if (rest.length > 0 && origin !== 'captain_say') {
      const input = rest.find((r) => r.kind === 'user_text');
      const actions = rest.filter((r) => r.kind === 'tool_call').length;
      const title = `${input === undefined ? 'Captain on its own' : firstLine(input.body)}${
        actions === 0 ? '' : ` · ${actions} command${actions === 1 ? '' : 's'}`
      }`;
      out.push({
        kind: 'folded',
        key: `fold-${turn.id}`,
        origin,
        title,
        rows: rest,
        at: rest[0]?.createdAt ?? '',
      });
    }
    for (const r of says) {
      out.push({
        kind: 'bubble',
        key: r.id,
        who: 'captain',
        text: r.body,
        at: r.createdAt,
        said: true,
      });
    }
  }
  return out;
}

function pushExpanded(out: DockItem[], rows: readonly CaptainMessage[]): void {
  let tools: CaptainMessage[] = [];
  const flush = () => {
    if (tools.length === 0) return;
    out.push({
      kind: 'tools',
      key: `tools-${tools[0]?.id ?? ''}`,
      rows: tools,
      failed: tools.filter((t) => t.ok === false).length,
    });
    tools = [];
  };
  for (const r of rows) {
    if (r.kind === 'tool_call') {
      tools.push(r);
      continue;
    }
    flush();
    if (r.kind === 'event') {
      out.push({ kind: 'note', key: r.id, text: r.body, at: r.createdAt });
    } else if (r.kind === 'user_text' && r.origin !== 'user') {
      // Show-all: an agent/system input, labelled, not dressed up as the person's message.
      out.push({ kind: 'note', key: r.id, text: `[${r.origin}] ${r.body}`, at: r.createdAt });
    } else {
      out.push({
        kind: 'bubble',
        key: r.id,
        who: r.kind === 'user_text' ? 'you' : 'captain',
        text: r.body,
        at: r.createdAt,
        said: false,
      });
    }
  }
  flush();
}

/** The newest tool call of a fold, on one short line; an MCP tool reads as connector: tool. */
export function lastCall(rows: readonly CaptainMessage[]): string {
  const body = rows.at(-1)?.body ?? '';
  const line = (body.split('\n')[0] ?? '').replace(/^mcp__([a-z0-9-]+)__/, '$1: ');
  return line.length > 80 ? `${line.slice(0, 79)}…` : line;
}
