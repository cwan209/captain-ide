import type { CodeDiff, DiffFile, TaskNode } from '@captain/protocol';
import { useState } from 'react';
import { useQuery } from '../../api/useQuery.ts';
import { DISPLAY_LABEL, displayTone, shortId } from '../../shared/format.ts';
import { ErrorLine } from '../../shared/ui/ErrorLine.tsx';

/**
 * The simple web version of the run-time tree, diff view and artifacts panel (#107; the TUI is the
 * main client, Luke 12/16): an indented tree instead of React Flow, a plain coloured patch instead
 * of Monaco. Selecting a node shows that node's diff (§19.3: select a node ↔ filter the diff).
 */
export function CodePanels(props: { task: TaskNode }) {
  const { task } = props;
  const [focus, setFocus] = useState<string>(task.id);
  const tree = useQuery('task.tree', task.childCount > 0 ? { rootId: task.id, depth: 32 } : null, [
    'task',
    'run',
  ]);
  const nodes = tree.data?.nodes ?? [];
  const focusId = nodes.some((n) => n.id === focus) || focus === task.id ? focus : task.id;
  return (
    <>
      {task.childCount > 0 ? (
        <section className="detail-section" data-testid="run-tree">
          <h2 className="section-title">Tree</h2>
          <ErrorLine error={tree.error} />
          <RunTree nodes={nodes} rootId={task.id} focus={focusId} onFocus={setFocus} />
        </section>
      ) : null}
      {/* Keyed by node: an open patch belongs to the node it was opened on. */}
      <Changes
        key={focusId}
        taskId={focusId}
        title={nodes.find((n) => n.id === focusId)?.title ?? task.title}
      />
      <Artifacts taskId={focusId} />
    </>
  );
}

function RunTree(props: {
  nodes: readonly TaskNode[];
  rootId: string;
  focus: string;
  onFocus: (id: string) => void;
}) {
  const depth = new Map<string, number>();
  return (
    <ul className="run-tree">
      {props.nodes.map((n) => {
        const d = n.id === props.rootId ? 0 : (depth.get(n.parentId ?? '') ?? 0) + 1;
        depth.set(n.id, d);
        const batch = n.parentId !== null && n.wave !== null ? `batch ${String(n.wave + 1)}` : '';
        const critical = n.parentId !== null && n.onCriticalPath && n.intent !== 'done';
        return (
          <li
            key={n.id}
            className={`${n.id === props.focus ? 'selected' : ''} ${critical ? 'critical' : ''}`}
            style={{ paddingLeft: `${String(d * 18)}px` }}
          >
            <button
              type="button"
              className="link-button"
              onClick={() => {
                props.onFocus(n.id);
              }}
            >
              <span className={`dot ${displayTone(n.displayState)}`} />
              {n.title}
            </button>
            <span className={`tone-${displayTone(n.displayState)}`}>
              {DISPLAY_LABEL[n.displayState]}
            </span>
            {batch === '' ? null : <span className="muted">{batch}</span>}
            {critical ? <span className="tone-bad">critical path</span> : null}
            {n.badges.total > 0 ? (
              <span className="muted">
                {n.badges.done}/{n.badges.total}
              </span>
            ) : null}
          </li>
        );
      })}
    </ul>
  );
}

const VIEW_LABEL: Record<CodeDiff['view'], string> = {
  worktree: 'live worktree (uncommitted included)',
  branch: 'its branch',
  merged: 'its merge commit',
  tree: 'whole branch, by subtask',
  none: 'nothing yet',
};

function Changes(props: { taskId: string; title: string }) {
  const diff = useQuery('code.diff', { taskId: props.taskId }, ['task', 'run']);
  const [open, setOpen] = useState<{ taskId: string; path: string } | null>(null);
  const d = diff.data;
  const overlaps = new Set(d?.overlaps.map((o) => o.path) ?? []);
  return (
    <section className="detail-section" data-testid="changes">
      <h2 className="section-title">Changes</h2>
      <p className="muted">
        {props.title}
        {d ? ` · ${VIEW_LABEL[d.view]}` : ''}
      </p>
      <ErrorLine error={diff.error} />
      {d?.note ? <p className="muted">{d.note}</p> : null}
      {d?.files.length === 0 && d.pending.length === 0 ? (
        <p className="empty">No changes.</p>
      ) : null}
      <FileList
        files={d?.files ?? []}
        overlaps={overlaps}
        onOpen={(path) => {
          setOpen({ taskId: props.taskId, path });
        }}
      />
      {d?.pending.map((p) => (
        <div key={p.taskId} className="pending">
          <p className="tone-warn">
            Not merged yet: {p.title} <span className="mono muted">{shortId(p.taskId)}</span>
          </p>
          <FileList
            files={p.files}
            overlaps={overlaps}
            onOpen={(path) => {
              setOpen({ taskId: p.taskId, path });
            }}
          />
        </div>
      ))}
      {open === null ? null : <Patch taskId={open.taskId} path={open.path} />}
    </section>
  );
}

const STATUS_CHAR: Record<DiffFile['status'], string> = {
  added: 'A',
  modified: 'M',
  deleted: 'D',
  renamed: 'R',
  copied: 'C',
  typechange: 'T',
  untracked: '?',
};

function FileList(props: {
  files: readonly DiffFile[];
  overlaps: ReadonlySet<string>;
  onOpen: (path: string) => void;
}) {
  if (props.files.length === 0) return null;
  return (
    <ul className="diff-files">
      {props.files.map((f) => (
        <li key={f.path}>
          <span className="mono muted">{STATUS_CHAR[f.status]}</span>
          <button
            type="button"
            className="link-button mono"
            onClick={() => {
              props.onOpen(f.path);
            }}
          >
            {f.path}
          </button>
          {props.overlaps.has(f.path) ? (
            <span className="tone-bad" title="changed by two or more subtasks">
              ⚠ overlap
            </span>
          ) : null}
          <span className="push mono">
            {f.binary ? (
              'binary'
            ) : (
              <>
                <span className="tone-ok">+{f.additions ?? 0}</span>{' '}
                <span className="tone-bad">−{f.deletions ?? 0}</span>
              </>
            )}
          </span>
        </li>
      ))}
    </ul>
  );
}

function Patch(props: { taskId: string; path: string }) {
  const got = useQuery('code.diff', { taskId: props.taskId, path: props.path }, ['task', 'run']);
  const text = got.data?.patch;
  return (
    <div className="patch" data-testid="patch">
      <div className="muted mono">
        {props.path}
        {got.data?.truncated === true ? ' · truncated' : ''}
      </div>
      <ErrorLine error={got.error} />
      {got.data && text === null ? <p className="muted">Binary file: no text diff.</p> : null}
      {text ? (
        <pre>
          {text.split('\n').map((l, i) => (
            <div key={i} className={lineClass(l)}>
              {l === '' ? ' ' : l}
            </div>
          ))}
        </pre>
      ) : null}
    </div>
  );
}

function lineClass(l: string): string {
  if (/^(\+\+\+|---|diff |index )/.test(l)) return 'meta';
  if (l.startsWith('+')) return 'add';
  if (l.startsWith('-')) return 'del';
  if (l.startsWith('@@')) return 'hunk';
  return '';
}

/** The newest verdicts and the commits on the task's branch (§5.6 artifacts have their own section). */
function Artifacts(props: { taskId: string }) {
  const verdicts = useQuery('verdict.list', { taskId: props.taskId }, ['task', 'run']);
  const commits = useQuery('task.commits', { id: props.taskId }, ['task', 'run']);
  const vs = verdicts.data?.items.slice(0, 3) ?? [];
  const cs = commits.data?.items ?? [];
  return (
    <section className="detail-section" data-testid="artifacts">
      <h2 className="section-title">Verdicts and commits</h2>
      <ErrorLine error={verdicts.error ?? commits.error} />
      {vs.length === 0 && cs.length === 0 && (commits.data?.branch ?? null) === null ? (
        <p className="empty">No verdicts or commits yet.</p>
      ) : null}
      {vs.map((v) => (
        <p key={v.id}>
          <span className={v.result === 'pass' ? 'tone-ok' : 'tone-bad'}>
            Verdict {v.result.toUpperCase()}
            {v.passed !== null && v.total !== null ? ` ${String(v.passed)}/${String(v.total)}` : ''}
          </span>{' '}
          <span className="muted">{v.summary}</span>
        </p>
      ))}
      {commits.data?.branch ? (
        <p className="mono muted">
          {commits.data.branch}
          {commits.data.mergedSha === null ? '' : ` · merged ${commits.data.mergedSha.slice(0, 8)}`}
        </p>
      ) : null}
      {cs.length > 0 ? (
        <ul className="commits">
          {cs.map((c) => (
            <li key={c.sha} className="mono">
              {c.sha.slice(0, 8)}
            </li>
          ))}
        </ul>
      ) : null}
    </section>
  );
}
