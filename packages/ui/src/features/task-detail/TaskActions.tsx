import type { TaskNode } from '@captain/protocol';
import { useState } from 'react';
import { useMutation } from '../../api/useMutation.ts';
import { navigate } from '../../routes.ts';
import { Emoji } from '../../shared/ui/Emoji.tsx';
import { ErrorLine } from '../../shared/ui/ErrorLine.tsx';

/**
 * What the TUI's task menu does, as buttons (Luke 12/19: the web follows the TUI): add a subtask,
 * cancel or reopen, archive (a second click confirms, like the TUI's), delete (the daemon asks).
 */
export function TaskActions(props: { task: TaskNode }) {
  const { task } = props;
  const create = useMutation('task.create');
  const update = useMutation('task.update');
  const archive = useMutation('task.archive');
  const remove = useMutation('task.delete');
  const [adding, setAdding] = useState(false);
  const [title, setTitle] = useState('');
  const [armed, setArmed] = useState(false);
  const closed = task.intent === 'done' || task.intent === 'cancelled';

  const setIntent = (intent: 'cancelled' | 'todo') =>
    void update.mutate({ id: task.id, expectVersion: task.version, patch: { intent } });

  const addChild = async () => {
    const t = title.trim();
    if (t === '') return;
    const made = await create.mutate({ title: t, parentId: task.id });
    if (made !== undefined) {
      setTitle('');
      setAdding(false);
    }
  };

  return (
    <div className="task-actions">
      <div className="actions">
        <button
          className="btn"
          aria-expanded={adding}
          onClick={() => {
            setAdding(!adding);
          }}
        >
          <Emoji e="➕" />
          Add subtask
        </button>
        {closed ? (
          <button
            className="btn"
            disabled={update.pending}
            onClick={() => {
              setIntent('todo');
            }}
          >
            <Emoji e="🔓" />
            Reopen
          </button>
        ) : (
          <button
            className="btn"
            disabled={update.pending}
            onClick={() => {
              setIntent('cancelled');
            }}
          >
            <Emoji e="🚫" />
            Cancel task
          </button>
        )}
        <button
          className={armed ? 'btn danger' : 'btn'}
          disabled={archive.pending}
          onBlur={() => {
            setArmed(false);
          }}
          onClick={() => {
            if (!armed) {
              setArmed(true);
              return;
            }
            setArmed(false);
            void archive.mutate({ id: task.id, stopRuns: true }).then((r) => {
              if (r !== undefined) navigate({ page: 'home' });
            });
          }}
        >
          <Emoji e="📥" />
          {armed ? 'Click again to archive (runs stop)' : 'Archive'}
        </button>
        <button
          className="btn danger"
          disabled={remove.pending}
          onClick={() =>
            void remove
              .mutate(
                { id: task.id, force: true },
                {
                  title: 'Delete this task for good?',
                  body: `"${task.title}" and everything under it, with its runs and logs. This cannot be undone.`,
                  action: 'Delete',
                },
              )
              .then((r) => {
                if (r !== undefined) navigate({ page: 'home' });
              })
          }
        >
          <Emoji e="❌" />
          Delete
        </button>
      </div>
      {adding ? (
        <form
          className="add-child"
          onSubmit={(e) => {
            e.preventDefault();
            void addChild();
          }}
        >
          <input
            aria-label="New subtask title"
            value={title}
            autoFocus
            onChange={(e) => {
              setTitle(e.target.value);
            }}
            onKeyDown={(e) => {
              if (e.key === 'Escape') setAdding(false);
            }}
          />
          <button className="btn" disabled={create.pending || title.trim() === ''}>
            Add
          </button>
        </form>
      ) : null}
      <ErrorLine error={create.error ?? update.error ?? archive.error ?? remove.error} />
    </div>
  );
}
