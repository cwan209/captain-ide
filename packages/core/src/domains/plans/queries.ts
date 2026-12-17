import { CaptainError, TaskSchema, type ResultOf } from '@captain/protocol';
import type { Db } from '../../db/types.ts';
import { resolveId } from '../../sql.ts';
import { tree } from '../tasks/queries.ts';
import { planMarkdown } from './markdown.ts';
import { findPlan } from './rows.ts';

export function get(db: Db, p: { id: string }): ResultOf<'plan.get'> {
  const id = TaskSchema.shape.id.parse(resolveId(db, 'task', p.id));
  const { nodes, deps } = tree(db, { rootId: id });
  const root = nodes.find((n) => n.id === id);
  if (root === undefined) throw new CaptainError('not_found', `no task ${p.id}`);
  const plan = findPlan(db, id);
  const { markdown, sections } = planMarkdown(root, nodes, deps, plan?.prose ?? '');
  return { plan, markdown, sections };
}
