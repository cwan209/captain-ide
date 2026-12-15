import type { TaskNode } from '@captain/protocol';
import { useMemo, useRef, useState } from 'react';
import { useQuery } from '../../api/useQuery.ts';
import { navigate } from '../../routes.ts';
import { age, cost, DISPLAY_LABEL, displayTone } from '../../shared/format.ts';
import { ErrorLine } from '../../shared/ui/ErrorLine.tsx';
import { Kbd } from '../../shared/ui/Kbd.tsx';
import { useHotkeys } from '../../shared/ui/useHotkeys.ts';
import { Badges, ChildProgress } from './Badges.tsx';
import { NewTask } from './NewTask.tsx';

type Filter = 'all' | 'needs' | 'active' | 'hideDone';

const needsYou = (n: TaskNode) =>
  n.badges.asksForUser > 0 ||
  n.badges.failed > 0 ||
  n.displayState === 'failed' ||
  n.displayState === 'verify';
const active = (n: TaskNode) => n.displayState === 'running' || n.badges.running > 0;
const finished = (n: TaskNode) => n.displayState === 'done' || n.displayState === 'cancelled';

const FILTERS: { id: Filter; label: string; test: (n: TaskNode) => boolean }[] = [
  { id: 'all', label: 'All', test: () => true },
  { id: 'needs', label: 'Needs you', test: needsYou },
  { id: 'active', label: 'Active', test: active },
  { id: 'hideDone', label: 'Hide done', test: (n) => !finished(n) },
];

/**
 * Home: top-level tasks only, flat. Children stay collapsed; their asks and failures show as badges
 * on the parent (design DECISIONS §1). Opening a parent's tree in place is M3; until then Enter or
 * double-click opens the task page.
 */
export function TaskList() {
  const tree = useQuery('task.tree', {}, ['task', 'run', 'ask']);
  const [filter, setFilter] = useState<Filter>('all');
  const [selected, setSelected] = useState(0);
  const newTaskRef = useRef<HTMLInputElement>(null);

  const nodes = useMemo(() => tree.data?.nodes.filter((n) => n.parentId === null) ?? [], [tree]);
  const test = FILTERS.find((f) => f.id === filter)?.test ?? (() => true);
  const shown = nodes.filter(test);
  const index = Math.max(0, Math.min(selected, shown.length - 1));
  const current = shown[index];

  const open = (n: TaskNode | undefined) => {
    if (n !== undefined) navigate({ page: 'task', taskId: n.id });
  };

  useHotkeys({
    j: () => {
      setSelected(Math.min(index + 1, Math.max(shown.length - 1, 0)));
    },
    k: () => {
      setSelected(Math.max(index - 1, 0));
    },
    Enter: () => {
      open(current);
    },
    c: () => newTaskRef.current?.focus(),
  });

  return (
    <section className="task-list" aria-label="Tasks">
      <div className="toolbar">
        <div className="chips" role="tablist">
          {FILTERS.map((f) => (
            <button
              key={f.id}
              role="tab"
              aria-selected={filter === f.id}
              className={filter === f.id ? 'chip on' : 'chip'}
              onClick={() => {
                setFilter(f.id);
                setSelected(0);
              }}
            >
              {f.label} <span className="count">{nodes.filter(f.test).length}</span>
            </button>
          ))}
        </div>
        <span className="hint">
          <Kbd>j</Kbd> <Kbd>k</Kbd> move · <Kbd>↵</Kbd> open · <Kbd>c</Kbd> new task
        </span>
      </div>

      <NewTask ref={newTaskRef} />
      <ErrorLine error={tree.error} />

      <table className="grid">
        <thead>
          <tr>
            <th>Task</th>
            <th className="w-prog">Subtasks</th>
            <th className="w-status">Status</th>
            <th className="w-model">Model</th>
            <th className="w-cost num">Cost</th>
            <th className="w-age">Updated</th>
          </tr>
        </thead>
        <tbody>
          {shown.map((n, i) => (
            <tr
              key={n.id}
              className={current?.id === n.id ? 'row selected' : 'row'}
              aria-selected={current?.id === n.id}
              data-task-id={n.id}
              onClick={() => {
                setSelected(i);
              }}
              onDoubleClick={() => {
                open(n);
              }}
            >
              <td>
                <span className={`dot ${displayTone(n.displayState)}`} />
                <a
                  className="title"
                  href={`#/task/${n.id}`}
                  onClick={(e) => {
                    e.stopPropagation();
                  }}
                >
                  {n.title}
                </a>
                <Badges badges={n.badges} />
              </td>
              <td>
                <ChildProgress badges={n.badges} />
              </td>
              <td className={`tone-${displayTone(n.displayState)}`}>
                {DISPLAY_LABEL[n.displayState]}
              </td>
              <td className="mono muted">
                {n.model ?? '—'}
                {n.effort === null ? '' : ` · ${n.effort}`}
              </td>
              <td className="mono muted num" title="All runs on this task and its subtasks">
                {n.badges.costUsd === 0
                  ? '—'
                  : cost({ costUsd: n.badges.costUsd, costIsEstimate: n.badges.costIsEstimate })}
              </td>
              <td className="mono muted">{age(n.updatedAt)}</td>
            </tr>
          ))}
        </tbody>
      </table>
      {tree.data !== undefined && shown.length === 0 ? (
        <p className="empty">
          {nodes.length === 0 ? 'No tasks yet. Create one above.' : 'Nothing matches this filter.'}
        </p>
      ) : null}
    </section>
  );
}
