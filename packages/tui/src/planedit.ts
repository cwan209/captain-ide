import type { TaskNode } from '@captain/protocol';

/**
 * Plan-time fields edited in place on a tree node (#163, DECISIONS §3): each key steps to the next
 * value, no form. The last step goes back to null, which means "the default" (config or the parent's).
 */
export const MODELS = ['haiku', 'sonnet', 'opus'] as const;
/** What `claude --effort` takes. */
export const EFFORTS = ['low', 'medium', 'high', 'xhigh', 'max'] as const;
export const SIZES = ['S', 'M', 'L'] as const;

/** The value after `current`; an unknown value (a full model id typed by hand) starts the cycle over. */
export function nextIn<T extends string>(cycle: readonly T[], current: string | null): T | null {
  if (current === null) return cycle[0] ?? null;
  const i = (cycle as readonly string[]).indexOf(current);
  if (i === -1) return cycle[0] ?? null;
  return cycle[i + 1] ?? null;
}

/**
 * What `d` does to a subtree. A plan still being written is thrown away for good; anything already
 * approved or ever run keeps its history, so it is archived (restorable from `^b h`).
 */
export function removalOf(
  sub: readonly TaskNode[],
  hasRuns: (id: string) => boolean,
): 'delete' | 'archive' {
  return sub.every((n) => n.phase === 'draft' && !hasRuns(n.id)) ? 'delete' : 'archive';
}

/** Is `id` inside the subtree of `ancestor` (itself included)? */
export function isUnder(
  nodes: readonly { id: string; parentId: string | null }[],
  id: string,
  ancestor: string,
): boolean {
  const parent = new Map<string, string | null>(nodes.map((n) => [n.id, n.parentId]));
  let at: string | null | undefined = id;
  while (at !== null && at !== undefined) {
    if (at === ancestor) return true;
    at = parent.get(at);
  }
  return false;
}

/** `sonnet · high · M`: the plan-time fields that are set, for a node's meta line. */
export function planFields(n: Pick<TaskNode, 'model' | 'effort' | 'size'>): string[] {
  return [n.model, n.effort, n.size === null ? null : `大小 ${n.size}`].filter(
    (x): x is string => x !== null,
  );
}
