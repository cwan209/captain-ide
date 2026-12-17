import type { PlanSection, TaskDep, TaskId, TaskNode } from '@captain/protocol';

/**
 * PLAN.md (design/DECISIONS.md §3): the prose as written, then the task tree rendered from the
 * tasks themselves. Never hand-edited, so it is regenerated on every read. Deterministic: the same
 * tree and prose give the same bytes. Field text is copied verbatim and its position reported in
 * `sections`, so a selection in the document maps back to the field a comment anchors to.
 *
 * Plan-time information only (size, model, effort, batch, critical path, deps), never run state.
 */
export function planMarkdown(
  root: TaskNode,
  nodes: readonly TaskNode[],
  deps: readonly TaskDep[],
  prose: string,
): { markdown: string; sections: PlanSection[] } {
  const lines: string[] = [];
  const sections: PlanSection[] = [];
  const byId = new Map(nodes.map((n) => [n.id, n]));
  const kids = new Map<string, TaskNode[]>();
  for (const n of nodes) {
    if (n.parentId === null || n.id === root.id || n.archivedAt !== null) continue;
    const list = kids.get(n.parentId);
    if (list === undefined) kids.set(n.parentId, [n]);
    else list.push(n);
  }
  for (const list of kids.values()) list.sort((a, b) => a.ord - b.ord || (a.id < b.id ? -1 : 1));

  /** Append field text verbatim, recording where it starts. */
  const field = (n: TaskNode, f: PlanSection['field'], text: string, lead = '') => {
    sections.push({ taskId: n.id, field: f, line: lines.length, col: lead.length });
    const [first = '', ...rest] = text.split('\n');
    lines.push(lead + first, ...rest);
  };

  field(root, 'title', root.title, '# ');
  if (root.brief.trim() !== '') {
    lines.push('');
    field(root, 'brief', root.brief.replace(/\n+$/, ''));
  }
  if (root.acceptance.trim() !== '') {
    lines.push('', '**Done when**', '');
    field(root, 'acceptance', root.acceptance.replace(/\n+$/, ''));
  }
  lines.push('', '## Plan', '');
  if (prose.trim() === '') {
    lines.push('_No plan prose yet._');
  } else {
    sections.push({ taskId: root.id, field: 'plan_prose', line: lines.length, col: 0 });
    lines.push(...prose.replace(/\n+$/, '').split('\n'));
  }

  const top = kids.get(root.id) ?? [];
  if (top.length === 0) return { markdown: `${lines.join('\n')}\n`, sections };
  lines.push('', '## Tasks');

  const titleOf = (id: TaskId) => byId.get(id)?.title ?? id;
  const walk = (n: TaskNode, number: string, depth: number) => {
    lines.push('');
    // Headings stop at h6; deeper tasks keep their number, which still shows the nesting.
    field(n, 'title', n.title, `${'#'.repeat(Math.min(6, depth + 2))} ${number} `);
    const facts = [
      n.size === null ? null : `size ${n.size}`,
      n.model === null ? null : `model ${n.model}`,
      n.effort === null ? null : `effort ${n.effort}`,
      n.wave === null ? null : `batch ${String(n.wave + 1)}`,
      n.onCriticalPath ? 'critical path' : null,
      n.isOption ? 'option' : null,
      n.phase === 'draft' ? 'draft' : null,
    ].filter((x): x is string => x !== null);
    const after = deps.filter((d) => d.blockedId === n.id).map((d) => titleOf(d.blockerId));
    if (after.length > 0) facts.push(`after: ${after.join(', ')}`);
    if (facts.length > 0) lines.push('', `_${facts.join(' · ')}_`);
    if (n.brief.trim() !== '') {
      lines.push('');
      field(n, 'brief', n.brief.replace(/\n+$/, ''));
    }
    if (n.acceptance.trim() !== '') {
      lines.push('', '**Done when**', '');
      field(n, 'acceptance', n.acceptance.replace(/\n+$/, ''));
    }
    (kids.get(n.id) ?? []).forEach((c, i) => {
      walk(c, `${number}.${String(i + 1)}`, depth + 1);
    });
  };
  top.forEach((n, i) => {
    walk(n, String(i + 1), 1);
  });
  return { markdown: `${lines.join('\n')}\n`, sections };
}
