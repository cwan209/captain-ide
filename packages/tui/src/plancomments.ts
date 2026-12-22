import type { CommentField, CommentThread, PlanSection } from '@captain/protocol';
import type { MdRow, MdSeg } from './markdown.ts';
import { type Data, type PlanDoc, runLabel } from './model.ts';
import { textWidth, truncate, wrap } from './width.ts';

/** Same as core's anchor context (comments/anchor.ts): enough to tell repeats apart. */
const CONTEXT_CHARS = 32;

type TextField = Exclude<CommentField, 'node'>;

/** The current text of a field PLAN.md copies verbatim (core plans/markdown.ts). */
export function fieldText(d: Data, doc: PlanDoc, taskId: string, field: TextField): string | null {
  if (field === 'plan_prose') return doc.prose.replace(/\n+$/, '');
  const t = d.nodes.find((n) => n.id === taskId);
  if (!t) return null;
  return field === 'title' ? t.title : t[field].replace(/\n+$/, '');
}

/** The field a PLAN.md source line belongs to, and its line index inside that field. */
export function fieldAt(
  d: Data,
  doc: PlanDoc,
  line: number,
): { section: PlanSection; text: string; index: number } | null {
  for (const section of doc.sections) {
    const text = fieldText(d, doc, section.taskId, section.field);
    if (text === null) continue;
    const n = text.split('\n').length;
    if (line >= section.line && line < section.line + n)
      return { section, text, index: line - section.line };
  }
  return null;
}

/** What `c` sends for source lines from..to: whole lines of one field, with context. */
export function quoteFor(
  d: Data,
  doc: PlanDoc,
  from: number,
  to: number,
): {
  taskId: string;
  field: TextField;
  quote: string;
  prefix: string;
  suffix: string;
} | null {
  const at = fieldAt(d, doc, from);
  if (!at) return null;
  const lines = at.text.split('\n');
  // A selection that runs past its field keeps to it: a quote never spans two fields.
  const last = Math.min(lines.length - 1, at.index + Math.max(0, to - from));
  const start = lines.slice(0, at.index).reduce((n, l) => n + l.length + 1, 0);
  const quote = lines.slice(at.index, last + 1).join('\n');
  if (quote.trim() === '') return null;
  const end = start + quote.length;
  return {
    taskId: at.section.taskId,
    field: at.section.field,
    quote,
    prefix: at.text.slice(Math.max(0, start - CONTEXT_CHARS), start),
    suffix: at.text.slice(end, end + CONTEXT_CHARS),
  };
}

/** Source lines a thread sits on now: its quote's lines, or its task's title line for `node`. */
export function threadLines(
  d: Data,
  doc: PlanDoc,
  t: CommentThread,
): { first: number; last: number } | null {
  if (t.field === 'node') {
    const s = doc.sections.find((x) => x.taskId === t.taskId && x.field === 'title');
    return s ? { first: s.line, last: s.line } : null;
  }
  if (t.field === 'code' || t.anchor === null) return null;
  const s = doc.sections.find((x) => x.taskId === t.taskId && x.field === t.field);
  const text = fieldText(d, doc, t.taskId, t.field);
  if (!s || text === null) return null;
  const lineOf = (i: number) => s.line + (text.slice(0, i).match(/\n/g)?.length ?? 0);
  return {
    first: lineOf(t.anchor.start),
    last: lineOf(Math.max(t.anchor.start, t.anchor.end - 1)),
  };
}

/** A row of the plan document as drawn: PLAN.md, or a comment shown under the line it is on. */
export type PlanRow =
  | { kind: 'md'; src: number; segs: MdSeg[]; commented: boolean }
  | {
      kind: 'comment';
      thread: CommentThread;
      text: string;
      tone: 'head' | 'body' | 'done' | 'orphan';
    };

/**
 * PLAN.md rows with every thread drawn inline under the last line it quotes (TUI.md §3: comments
 * under the md line). Resolved threads fold to one line; orphaned ones gather at the end, not lost.
 */
export function withComments(
  d: Data,
  doc: PlanDoc,
  rows: readonly MdRow[],
  threads: readonly CommentThread[],
  width: number,
): PlanRow[] {
  const under = new Map<number, CommentThread[]>();
  const lit = new Set<number>();
  const orphans: CommentThread[] = [];
  for (const t of threads) {
    // A resolved thread whose text has since changed (often by the fix it asked for) stays under
    // its task's title, so the answer can still be read.
    const at =
      t.state === 'orphaned'
        ? null
        : (threadLines(d, doc, t) ??
          (t.state === 'resolved' ? threadLines(d, doc, { ...t, field: 'node' }) : null));
    if (!at) {
      if (t.state !== 'resolved') orphans.push(t);
      continue;
    }
    if (t.state === 'open') for (let l = at.first; l <= at.last; l++) lit.add(l);
    const list = under.get(at.last) ?? [];
    list.push(t);
    under.set(at.last, list);
  }
  const out: PlanRow[] = [];
  rows.forEach((r, i) => {
    out.push({ kind: 'md', src: r.src, segs: r.segs, commented: lit.has(r.src) });
    // After the last row of the source line.
    if (rows[i + 1]?.src === r.src) return;
    for (const t of under.get(r.src) ?? []) out.push(...threadRows(d, t, width));
  });
  const [first] = orphans;
  if (first) {
    out.push({
      kind: 'comment',
      thread: first,
      text: '── 找不到原文的评论（原文改了或任务删了）──',
      tone: 'orphan',
    });
    for (const t of orphans) out.push(...threadRows(d, t, width, true));
  }
  return out;
}

/**
 * Who wrote a comment, in words: `run:r_…` read as "run" (#194), so a plan check's findings had no
 * name; a run now reads as its job (计划检查, worker, leader).
 */
export function commentAuthor(d: Data, author: string): string {
  if (author === 'user') return '你';
  if (author.startsWith('run:')) {
    const run = d.runs.get(author.slice('run:'.length));
    return run === undefined ? 'agent' : runLabel(run);
  }
  return author.split(':')[0] ?? author;
}

function threadRows(d: Data, t: CommentThread, width: number, orphan = false): PlanRow[] {
  const who = (a: string) => commentAuthor(d, a);
  if (t.state === 'resolved') {
    const first = t.comments[0];
    // The count stays at the end however narrow the pane: the gist gives way first (Mac mini 12/17).
    const count = `（${String(t.comments.length)} 条）`;
    const lead = `  ✓ 已解决 · ${who(first?.author ?? '')}：`;
    const room = Math.max(1, width - textWidth(lead) - textWidth(count));
    const text = `${lead}${truncate(firstLine(first?.body ?? ''), room)}${count}`;
    return [{ kind: 'comment', thread: t, text, tone: 'done' }];
  }
  const out: PlanRow[] = [];
  const label = t.label === null ? '' : `[${t.label}] `;
  const where = t.field === 'node' ? '（整个节点）' : orphan ? `「${firstLine(t.quote)}」` : '';
  const push = (text: string, tone: 'head' | 'body') => {
    out.push({ kind: 'comment', thread: t, text, tone });
  };
  const body = (text: string, first: number) => {
    // The lead takes room on the first row only (a label can be long); later rows hang at 7.
    const head = wrap(text, first)[0] ?? '';
    // wrap's rows are prefixes of the text (a break drops only the space it broke at).
    const tail = text.slice(head.length).replace(/^ +/, '').replace(/^\n/, '');
    return tail === '' ? [head] : [head, ...wrap(tail, Math.max(8, width - 7))];
  };
  t.comments.forEach((c, i) => {
    let lead = i === 0 ? `  💬 ${label}${where}` : '     ↳ ';
    const text = `${who(c.author)}：${c.body}`;
    if (width - textWidth(lead) < 8) {
      // Too narrow to share a row: the lead gets its own and the words all hang below it.
      push(truncate(lead, width), i === 0 ? 'head' : 'body');
      lead = ' '.repeat(7);
    }
    body(text, Math.max(8, width - textWidth(lead))).forEach((l, j) => {
      push(`${j === 0 ? lead : ' '.repeat(7)}${l}`, i === 0 && j === 0 ? 'head' : 'body');
    });
  });
  return out;
}

function firstLine(s: string): string {
  const l = s.split('\n')[0] ?? '';
  return l.length > 24 ? `${l.slice(0, 24)}…` : l;
}
