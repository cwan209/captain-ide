import type { CommentThread, TaskNode } from '@captain/protocol';
import { describe, expect, test } from 'vitest';
import { renderSource } from '../src/markdown.ts';
import { EMPTY, type Data, type PlanDoc } from '../src/model.ts';
import { fieldAt, quoteFor, threadLines, withComments } from '../src/plancomments.ts';
import { textWidth } from '../src/width.ts';

const task = (id: string, title: string, brief: string): TaskNode =>
  ({ id, parentId: null, title, brief, acceptance: '' }) as unknown as TaskNode;

const d: Data = { ...EMPTY, nodes: [task('t_a', 'Login', 'line one\nline two\nline three')] };
// "# Login", "", "line one", "line two", "line three", "", "## Plan", "", "prose here"
const doc: PlanDoc = {
  prose: 'prose here',
  version: 1,
  markdown: '# Login\n\nline one\nline two\nline three\n\n## Plan\n\nprose here\n',
  sections: [
    { taskId: 't_a' as never, field: 'title', line: 0, col: 2 },
    { taskId: 't_a' as never, field: 'brief', line: 2, col: 0 },
    { taskId: 't_a' as never, field: 'plan_prose', line: 8, col: 0 },
  ],
};

const thread = (over: Partial<CommentThread>): CommentThread =>
  ({
    id: 'ct_1',
    taskId: 't_a',
    field: 'brief',
    quote: 'line two',
    state: 'open',
    label: null,
    anchor: { start: 9, end: 17 },
    comments: [{ author: 'user', body: 'why?' }],
    ...over,
  }) as unknown as CommentThread;

describe('quoteFor', () => {
  test('whole lines of one field, with context either side', () => {
    expect(quoteFor(d, doc, 3, 3)).toEqual({
      taskId: 't_a',
      field: 'brief',
      quote: 'line two',
      prefix: 'line one\n',
      suffix: '\nline three',
    });
  });

  test('a selection past the end of its field stays inside it', () => {
    expect(quoteFor(d, doc, 3, 8)?.quote).toBe('line two\nline three');
  });

  test('lines that are no field (headings PLAN.md adds, blanks) cannot be quoted', () => {
    expect(quoteFor(d, doc, 6, 6)).toBeNull();
    expect(fieldAt(d, doc, 1)).toBeNull();
  });
});

test('threadLines: quote lines, a node thread on its title line', () => {
  expect(threadLines(d, doc, thread({}))).toEqual({ first: 3, last: 3 });
  expect(threadLines(d, doc, thread({ field: 'node', anchor: null }))).toEqual({
    first: 0,
    last: 0,
  });
});

describe('withComments', () => {
  const rows = renderSource(doc.markdown, 60);
  test('a folded resolved thread fits the width and keeps its count at the end', () => {
    const body = '建议补充：(1) node --test 跑通（端口 3000）';
    const resolved = thread({
      state: 'resolved',
      comments: [
        { author: 'user', body },
        { author: 'captain', body: 'ok' },
      ] as never,
    });
    for (const width of [30, 40, 60]) {
      const row = withComments(d, doc, renderSource(doc.markdown, width), [resolved], width).find(
        (r) => r.kind === 'comment',
      );
      expect(textWidth(row?.text ?? '')).toBeLessThanOrEqual(width);
      expect(row?.text.endsWith('（2 条）')).toBe(true);
    }
  });

  // Mac mini 12/17: a labelled first row ran past the width and its end was cut off.
  test('comment rows fit the width and lose no text, a long label included', () => {
    const body =
      '建议补充：(1) node --test 跑通（端口 3000）\n(2) 写清 README 的用法，再加一个 curl 例子';
    for (const width of [24, 30, 40, 56]) {
      const out = withComments(
        d,
        doc,
        renderSource(doc.markdown, width),
        [thread({ label: 'missing_acceptance', comments: [{ author: 'user', body }] as never })],
        width,
      ).filter((r) => r.kind === 'comment');
      for (const r of out) expect(textWidth(r.text)).toBeLessThanOrEqual(width);
      const joined = out
        .map((r) => r.text)
        .join('')
        .replace(/\s/g, '');
      for (const bit of ['node--test', '端口3000', 'curl例子', '建议补充'])
        expect(joined).toContain(bit);
    }
  });
  // #194 A1: an English first row was cut at the pane edge ("…and their acc", then "fixtures…").
  test('English words wrap whole after a lead: none is cut or lost', () => {
    const body =
      'Spell out the unit tests for each subtask and their acceptance fixtures, so a reviewer can check them';
    for (const width of [30, 41, 52, 60]) {
      const out = withComments(
        d,
        doc,
        renderSource(doc.markdown, width),
        [thread({ label: 'missing_acceptance', comments: [{ author: 'user', body }] as never })],
        width,
      ).filter((r) => r.kind === 'comment');
      for (const r of out) expect(textWidth(r.text)).toBeLessThanOrEqual(width);
      const words = out
        .map((r) => r.text)
        .join(' ')
        .split(/\s+/)
        .filter((w) => w !== '');
      // Every word of the body arrives whole and in order (the first carries 你：).
      const tail = words.slice(words.findIndex((w) => w.endsWith('Spell')) + 1);
      expect(tail.join(' ')).toBe(body.split(' ').slice(1).join(' '));
    }
  });
  test('a thread goes under its line, which is marked; orphans gather at the end', () => {
    const out = withComments(
      d,
      doc,
      rows,
      [thread({}), thread({ id: 'ct_2' as never, state: 'orphaned', anchor: null, quote: 'gone' })],
      60,
    );
    const i = out.findIndex((r) => r.kind === 'comment');
    expect(out[i - 1]).toMatchObject({ kind: 'md', src: 3, commented: true });
    expect(out[i]).toMatchObject({ text: '  💬 你：why?' });
    expect(out.at(-2)).toMatchObject({ tone: 'orphan' });
    expect(out.at(-1)).toMatchObject({ text: '  💬 「gone」你：why?' });
  });

  test('a resolved thread folds to one line; with its text gone it sits under the title', () => {
    const out = withComments(
      d,
      doc,
      rows,
      [thread({ state: 'resolved', anchor: null, quote: 'gone' })],
      60,
    );
    const i = out.findIndex((r) => r.kind === 'comment');
    expect(out[i - 1]).toMatchObject({ kind: 'md', src: 0, commented: false });
    expect(out[i]).toMatchObject({ text: '  ✓ 已解决 · 你：why?（1 条）', tone: 'done' });
  });
});
