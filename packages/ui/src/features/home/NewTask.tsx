import { forwardRef, useState } from 'react';
import { useMutation } from '../../api/useMutation.ts';
import { useQuery } from '../../api/useQuery.ts';
import { ErrorLine } from '../../shared/ui/ErrorLine.tsx';

type Mode = 'plan' | 'run';

/** Not a directory name: a repository's name never starts with a NUL. */
const NO_REPO = '\0none';

/**
 * Task creation, with the TUI's ^b c choice of how it starts (Luke 12/19): Plan first (default)
 * makes a draft that runs only after its plan is approved; Run now makes the same draft and
 * approves it at once, so the scheduler starts its worker like any one-step plan. Approving needs
 * a brief and acceptance criteria, so Run now asks for both; a plan's are edited on the task page.
 * A workspace that is a folder of repositories asks which one, or none (#353), like ^b c: the
 * daemon refuses runnable work with nowhere to run, and its answer named CLI flags.
 */
export const NewTask = forwardRef<HTMLInputElement>(function NewTask(_props, ref) {
  const [title, setTitle] = useState('');
  const [mode, setMode] = useState<Mode>('plan');
  const [brief, setBrief] = useState('');
  const [acceptance, setAcceptance] = useState('');
  // '' = not chosen yet, NO_REPO = no repository, else a directory under the workspace.
  const [repo, setRepo] = useState('');
  const ws = useQuery('system.repos', {}, []);
  const repos = ws.data?.workspaceIsRepo === false ? ws.data.repos : null;
  const pickRepo = repos !== null;
  const create = useMutation('task.create');
  const approve = useMutation('plan.approve');
  const run = mode === 'run';
  const ready =
    title.trim() !== '' &&
    (!pickRepo || repo !== '') &&
    (!run || (brief.trim() !== '' && acceptance.trim() !== ''));

  const submit = async () => {
    if (!ready) return;
    const res = await create.mutate({
      title: title.trim(),
      phase: 'draft',
      ...(!pickRepo ? {} : repo === NO_REPO ? { noRepo: true } : { repo }),
      ...(run ? { brief: brief.trim(), acceptance: acceptance.trim() } : {}),
    });
    if (res === undefined) return;
    // A refused approval leaves the draft in the list, and the error says why.
    if (
      run &&
      (await approve.mutate({ id: res.task.id, expectVersion: res.task.version })) === undefined
    )
      return;
    setTitle('');
    setBrief('');
    setAcceptance('');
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
      {repos !== null ? (
        <select
          aria-label="Repository"
          value={repo}
          onChange={(e) => {
            setRepo(e.target.value);
          }}
        >
          <option value="" disabled>
            Repository…
          </option>
          {repos.map((r) => (
            <option key={r} value={r}>
              {r}
            </option>
          ))}
          <option value={NO_REPO}>No repository (files in Artifacts/)</option>
        </select>
      ) : null}
      <div className="chips" role="radiogroup" aria-label="How it starts">
        {(
          [
            ['plan', 'Plan first', 'A draft: nothing runs until you approve its plan'],
            ['run', 'Run now', 'Approved at once: a worker starts on it'],
          ] as const
        ).map(([value, label, hint]) => (
          <button
            key={value}
            type="button"
            role="radio"
            aria-checked={mode === value}
            title={hint}
            className={mode === value ? 'btn primary' : 'btn'}
            onClick={() => {
              setMode(value);
            }}
          >
            {label}
          </button>
        ))}
      </div>
      <button type="submit" className="btn" disabled={create.pending || approve.pending || !ready}>
        Create
      </button>
      {run ? (
        <div className="new-task-run">
          <input
            aria-label="Brief"
            placeholder="What to do (needed to run now)"
            value={brief}
            onChange={(e) => {
              setBrief(e.target.value);
            }}
          />
          <input
            aria-label="Acceptance criteria"
            placeholder="How we know it is done (needed to run now)"
            value={acceptance}
            onChange={(e) => {
              setAcceptance(e.target.value);
            }}
          />
        </div>
      ) : null}
      <ErrorLine error={create.error ?? approve.error} />
    </form>
  );
});
