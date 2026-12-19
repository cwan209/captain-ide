import type { Artifact, ArtifactKind, TaskNode } from '@captain/protocol';
import { useQuery } from '../../api/useQuery.ts';
import { hrefFor } from '../../routes.ts';

const GROUPS: readonly { title: string; kinds: readonly ArtifactKind[] }[] = [
  { title: 'Pull requests', kinds: ['pr'] },
  { title: 'Plans and reports', kinds: ['plan', 'report'] },
  { title: 'Wiki', kinds: ['wiki'] },
  { title: 'Evidence', kinds: ['evidence'] },
];

function href(a: Artifact): string | null {
  if (a.kind === 'wiki') return hrefFor({ page: 'wiki', pageId: a.ref });
  return /^https?:\/\//.test(a.ref) ? a.ref : null;
}

/**
 * What this task and its subtasks produced, grouped by type (design §1 right column, §5.6), plus
 * the wiki pages the task uses. Each links to the artifact; the task it came from is named.
 */
export function Artifacts(props: { task: TaskNode }) {
  const { task } = props;
  const made = useQuery('artifact.list', { rootId: task.id }, ['task']);
  const used = useQuery('wiki.list', { taskId: task.id }, []);
  const items = made.data?.items ?? [];
  const pages = (used.data?.items ?? []).filter(
    (p) => !items.some((a) => a.kind === 'wiki' && a.ref === p.id),
  );
  if (items.length === 0 && pages.length === 0) return null;
  return (
    <section className="detail-section artifacts">
      <h2 className="section-title">Artifacts</h2>
      {GROUPS.map((g) => {
        const rows = items.filter((a) => g.kinds.includes(a.kind));
        const extra = g.kinds.includes('wiki') ? pages : [];
        if (rows.length === 0 && extra.length === 0) return null;
        return (
          <div key={g.title}>
            <div className="muted">{g.title}</div>
            <ul>
              {rows.map((a) => {
                const to = href(a);
                const label = a.title ?? a.ref;
                return (
                  <li key={a.id}>
                    {to === null ? (
                      <span className="mono">{label}</span>
                    ) : (
                      <a
                        href={to}
                        target={a.kind === 'wiki' ? undefined : '_blank'}
                        rel="noreferrer"
                      >
                        {label}
                      </a>
                    )}
                    {a.state === 'draft' ? <span className="muted"> · draft</span> : null}
                    {a.taskId === task.id ? null : (
                      <a className="muted mono" href={hrefFor({ page: 'task', taskId: a.taskId })}>
                        {' '}
                        · {a.taskId.slice(-8)}
                      </a>
                    )}
                  </li>
                );
              })}
              {extra.map((p) => (
                <li key={p.id}>
                  <a href={hrefFor({ page: 'wiki', pageId: p.id })}>{p.title}</a>
                  <span className="muted"> · used</span>
                </li>
              ))}
            </ul>
          </div>
        );
      })}
    </section>
  );
}
