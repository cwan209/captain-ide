import { z } from 'zod';

// Captain's stream-json events (untrusted agent output, §10.5): only the parts the raw view shows.
const Block = z.looseObject({
  type: z.string(),
  text: z.string().optional(),
  name: z.string().optional(),
  input: z.unknown().optional(),
  content: z.unknown().optional(),
  is_error: z.boolean().optional(),
});
const Event = z.looseObject({
  type: z.string(),
  subtype: z.string().optional(),
  message: z.looseObject({ content: z.union([z.string(), z.array(Block)]) }).optional(),
  total_cost_usd: z.number().optional(),
  duration_ms: z.number().optional(),
});

const MAX = 300;

function clip(s: string): string {
  const one = s.replace(/\s+/g, ' ').trim();
  return one.length > MAX ? `${one.slice(0, MAX)}…` : one;
}

function text(v: unknown): string {
  if (typeof v === 'string') return v;
  if (v === undefined) return '';
  try {
    return JSON.stringify(v);
  } catch {
    return '(unprintable)';
  }
}

/** One readable line per raw event part, for `^b r`. Unknown shapes show as JSON. */
export function rawLines(events: readonly { line: number; data: unknown }[]): string {
  const out: string[] = [];
  for (const e of events) {
    const p = Event.safeParse(e.data);
    if (!p.success) {
      out.push(`?     ${clip(text(e.data))}`);
      continue;
    }
    const ev = p.data;
    const content = ev.message?.content;
    const blocks =
      typeof content === 'string' ? [{ type: 'text', text: content }] : (content ?? []);
    switch (ev.type) {
      case 'assistant':
        for (const b of blocks) {
          if (b.type === 'text' && b.text) out.push(`cap   ${clip(b.text)}`);
          else if (b.type === 'tool_use') out.push(`tool  ${b.name ?? '?'} ${clip(text(b.input))}`);
          else if (b.type === 'thinking') out.push('think …');
        }
        break;
      case 'user':
        for (const b of blocks) {
          if (b.type === 'tool_result')
            out.push(`${b.is_error === true ? 'err' : 'out'}   ${clip(text(b.content))}`);
          else if (b.type === 'text' && b.text) out.push(`in    ${clip(b.text)}`);
        }
        break;
      case 'result': {
        const cost = ev.total_cost_usd === undefined ? '' : ` $${ev.total_cost_usd.toFixed(4)}`;
        const secs = ev.duration_ms === undefined ? '' : ` ${(ev.duration_ms / 1000).toFixed(1)} s`;
        out.push(`──── 回合结束${secs}${cost} ────`);
        break;
      }
      default:
        out.push(`${ev.type}${ev.subtype ? `/${ev.subtype}` : ''}`);
    }
  }
  return out.length > 0 ? out.join('\n') : '（还没有事件）';
}
