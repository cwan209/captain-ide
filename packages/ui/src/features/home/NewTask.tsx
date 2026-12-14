import { forwardRef, useState } from 'react';
import { useMutation } from '../../api/useMutation.ts';
import { ErrorLine } from '../../shared/ui/ErrorLine.tsx';

/** One-line task creation. Brief and acceptance are edited on the task page. */
export const NewTask = forwardRef<HTMLInputElement>(function NewTask(_props, ref) {
  const [title, setTitle] = useState('');
  const create = useMutation('task.create');

  const submit = async () => {
    const t = title.trim();
    if (t === '') return;
    const res = await create.mutate({ title: t });
    if (res !== undefined) setTitle('');
  };

  return (
    <form
      className="new-task"
      onSubmit={(e) => {
        e.preventDefault();
        void submit();
      }}
    >
      <input
        ref={ref}
        aria-label="New task title"
        placeholder="New top-level task… (c)"
        value={title}
        maxLength={200}
        onChange={(e) => {
          setTitle(e.target.value);
        }}
        onKeyDown={(e) => {
          if (e.key === 'Escape') e.currentTarget.blur();
        }}
      />
      <button type="submit" className="btn" disabled={create.pending || title.trim() === ''}>
        Create
      </button>
      <ErrorLine error={create.error} />
    </form>
  );
});
