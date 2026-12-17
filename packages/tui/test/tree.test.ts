import { describe, expect, test } from 'vitest';
import { Grid, gridText, PLAIN } from '../src/screen.ts';
import { drawBoxes, drawList, layoutBoxes, scrollTo, type TreeItem } from '../src/tree.ts';

const S = {
  box: PLAIN,
  selectedBox: PLAIN,
  criticalBox: PLAIN,
  litBox: PLAIN,
  title: PLAIN,
  meta: PLAIN,
  line: PLAIN,
  dep: PLAIN,
  barDone: PLAIN,
  barTodo: PLAIN,
};
const it = (
  id: string,
  parentId: string | null,
  title: string,
  icon: string,
  meta = 'worker',
  waitsFor: string[] = [],
  progress: number | null = null,
): TreeItem => ({ id, parentId, icon, title, meta, waitsFor, progress });

const ITEMS = [
  it('a', null, '修登录重试', '🔄', 'leader · 2/5', [], 0.4),
  it('b', 'a', '复现 bug', '✅'),
  it('c', 'a', '改重试逻辑', '🔄', 'worker', ['复现 bug']),
  it('d', 'c', '加 jitter', '⏸️'),
  it('e', 'a', '写测试', '🙋'),
];

describe('box tree', () => {
  test('compact: depth goes right, siblings stack, connectors join parent and children', () => {
    const g = new Grid(60, 9);
    const l = layoutBoxes(ITEMS, { compact: true, maxBoxWidth: 24 });
    drawBoxes(g, { x: 0, y: 0, w: 60, h: 9 }, l, S, 'c', { x: 0, y: 0 });
    expect(gridText(g)).toBe(
      [
        '╭───────────────╮    ╭───────────────╮',
        '│ 🔄 修登录重试 │─┬──│ ✅ 复现 bug   │',
        '╰───────────────╯ │  ╰───────────────╯',
        '                  │  ╭───────────────╮    ╭──────────────╮',
        '                  ├──│ 🔄 改重试逻辑 │────│ ⏸️ 加 jitter │',
        '                  │  ╰───────────────╯    ╰──────────────╯',
        '                  │  ╭───────────────╮',
        '                  └──│ 🙋 写测试     │',
        '                     ╰───────────────╯',
      ].join('\n'),
    );
    expect(l.order).toEqual(['a', 'b', 'c', 'd', 'e']);
  });

  test('full boxes show meta, deps and progress; the inline input puts the cursor in the box', () => {
    const g = new Grid(60, 13);
    const items = ITEMS.map((i) => (i.id === 'c' ? { ...i, input: 'hi' } : i));
    const l = layoutBoxes(items, { compact: false, maxBoxWidth: 24 });
    const cursor = drawBoxes(g, { x: 0, y: 0, w: 60, h: 13 }, l, S, 'c', { x: 0, y: 0 });
    const text = gridText(g);
    expect(text).toContain('│ leader · 2/5  │');
    expect(text).toContain('│ █████░░░░░░░░ │');
    expect(text).toContain('│ > hi');
    expect(text).toContain('│ ⇠ 复现 bug');
    expect(cursor).toEqual({ x: 27, y: 6 });
  });

  test('nothing is drawn outside the area, even when scrolled', () => {
    const g = new Grid(30, 6);
    g.fill({ x: 0, y: 0, w: 30, h: 6 }, PLAIN, '.');
    const l = layoutBoxes(ITEMS, { compact: true, maxBoxWidth: 24 });
    const area = { x: 5, y: 1, w: 20, h: 4 };
    const scroll = scrollTo(l, 'd', area, { x: 0, y: 0 });
    expect(scroll.x).toBeGreaterThan(0);
    drawBoxes(g, area, l, S, 'd', scroll);
    const rows = gridText(g).split('\n');
    expect(rows[0]).toBe('.'.repeat(30));
    expect(rows[5]).toBe('.'.repeat(30));
    for (const r of rows) {
      expect(r.startsWith('.....')).toBe(true);
      expect(r.endsWith('.....')).toBe(true);
    }
    expect(gridText(g)).toContain('加 jitter');
  });

  // #194 A2: selecting a child scrolled the plan tree sideways and cut the root mid-title.
  test('boxes shrink to fit the pane, so the root keeps the start of its title', () => {
    const items = [
      it('r', null, 'Add due dates to the todo CLI', '📝', 'leader · plan'),
      it('a', 'r', 'Parse --due flags in the add command', '📝'),
      it('b', 'r', 'Sort and show overdue items in list', '📝'),
    ];
    const area = { x: 0, y: 0, w: 48, h: 12 };
    const l = layoutBoxes(items, { compact: false, maxBoxWidth: 36, fitWidth: area.w });
    expect(l.width).toBeLessThanOrEqual(area.w);
    const scroll = scrollTo(l, 'b', area, { x: 0, y: 0 });
    expect(scroll.x).toBe(0);
    const g = new Grid(48, 12);
    drawBoxes(g, area, l, S, 'b', scroll);
    expect(gridText(g).split('\n')[1]).toMatch(/^│ 📝 Add due dates/);
  });

  test('a tree too deep to fit scrolls by whole columns, never into a box', () => {
    const items = [
      it('r', null, 'Root task with a long title', '📝'),
      it('a', 'r', 'Child task with a long title', '📝'),
      it('b', 'a', 'Grandchild with a long title', '📝'),
    ];
    const l = layoutBoxes(items, { compact: true, maxBoxWidth: 36, fitWidth: 40 });
    const cols = l.nodes.map((n) => n.x);
    for (const sel of ['b', 'a', 'r']) {
      const s = scrollTo(l, sel, { w: 40, h: 10 }, { x: 0, y: 0 });
      expect(cols).toContain(s.x);
    }
    // An old scroll that sat mid-box snaps back to that box's column.
    expect(scrollTo(l, 'a', { w: 40, h: 10 }, { x: (cols[1] ?? 0) + 3, y: 0 }).x).toBe(cols[1]);
  });

  test('list mode draws the same tree as tree(1) lines', () => {
    const g = new Grid(50, 5);
    drawList(g, { x: 0, y: 0, w: 50, h: 5 }, ITEMS, S, 'c', 0);
    expect(gridText(g)).toBe(
      [
        '🔄 修登录重试  leader · 2/5',
        '├─ ✅ 复现 bug  worker',
        '├─ 🔄 改重试逻辑  worker  ⇠ 复现 bug',
        '│  └─ ⏸️ 加 jitter  worker',
        '└─ 🙋 写测试  worker',
      ].join('\n'),
    );
  });
});
