import { type PlanProblem, PlanProblemSchema, type TaskNode } from '@captain/protocol';
import { useMutation } from '../../api/useMutation.ts';
import { useQuery } from '../../api/useQuery.ts';
import { ErrorLine } from '../../shared/ui/ErrorLine.tsx';
import { Markdown } from '../../shared/ui/Markdown.tsx';

const Problems = PlanProblemSchema.array();

/** plan.approve's refusal lists, per leaf, what it lacks (`data.problems`). */
function problemsOf(data: unknown): PlanProblem[] {
  if (typeof data !== 'object' || data === null || !('problems' in data)) return [];
  const r = Problems.safeParse(data.problems);
  return r.success ? r.data : [];
}

/**
 * The plan in the browser (§9.5, #162): PLAN.md read-only and one Approve button. Editing the tree
 * and comments live in the TUI.
 */
export function PlanPanel(props: { task: TaskNode }) {
  const { task } = props;
  const shown = task.childCount > 0 || task.phase === 'draft';
  const plan = useQuery('plan.get', shown ? { id: task.id } : null, ['task']);
  const tree = useQuery('task.tree', shown ? { rootId: task.id, depth: 32 } : null, ['task']);
  const approve = useMutation('plan.approve');
  if (!shown) return null;
  // Subtasks only, as Captain and the TUI count them (Mac mini 12/17: "4 draft" for 3 subtasks).
  const drafts = (tree.data?.nodes ?? []).filter(
    (n) => n.id !== task.id && n.phase === 'draft' && n.archivedAt === null,
  ).length;
  const draftRoot = task.phase === 'draft';
  const problems = problemsOf(approve.error?.data);
  return (
    <section className="detail-section plan-panel" aria-label="Plan">
      <div className="plan-head">
        <h2 className="section-title">
          Plan{' '}
          <span className="count">
            {drafts > 0
              ? `${String(drafts)} subtask${drafts === 1 ? '' : 's'} in draft`
              : draftRoot
                ? 'draft'
                : 'approved'}
          </span>
        </h2>
        {drafts > 0 || draftRoot ? (
          <button
            className="btn primary"
            disabled={approve.pending}
            onClick={() => void approve.mutate({ id: task.id, expectVersion: task.version })}
          >
            Approve plan
          </button>
        ) : null}
      </div>
      {problems.length > 0 ? (
        <ul className="plan-problems" role="alert">
          {problems.map((p) => (
            <li key={`${p.taskId}:${p.problem}`}>{p.message}</li>
          ))}
        </ul>
      ) : (
        <ErrorLine error={approve.error} />
      )}
      <ErrorLine error={plan.error} />
      {plan.data === undefined ? (
        <p className="muted">Loading…</p>
      ) : (
        // The page header already is the task's title: PLAN.md's own `# title` would repeat it.
        <Markdown source={plan.data.markdown.replace(/^# .*\n/, '')} />
      )}
    </section>
  );
}
