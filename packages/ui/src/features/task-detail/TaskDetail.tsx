import type { Run, TaskNode } from '@captain/protocol';
import { useState, type ReactNode } from 'react';
import { useMutation } from '../../api/useMutation.ts';
import { Artifacts } from './Artifacts.tsx';
import { useQuery } from '../../api/useQuery.ts';
import {
  DISPLAY_LABEL,
  age,
  clock,
  cost,
  displayTone,
  isLive,
  shortId,
} from '../../shared/format.ts';
import { planCheckRuns } from '../../shared/streamJson.ts';
import { ErrorLine } from '../../shared/ui/ErrorLine.tsx';
import { Kbd } from '../../shared/ui/Kbd.tsx';
import { useHotkeys } from '../../shared/ui/useHotkeys.ts';
import { BrowserPane } from '../browser/BrowserPane.tsx';
import { CodePanels } from '../code/CodePanels.tsx';
import { PlanPanel } from './PlanPanel.tsx';
import { RunsTable } from './RunsTable.tsx';
import { TaskActions } from './TaskActions.tsx';
import { TerminalPane } from './TerminalPane.tsx';
import { Emoji } from '../../shared/ui/Emoji.tsx';

export function TaskDetail(props: { taskId: string }) {
  const { taskId } = props;
  const got = useQuery('task.get', { id: taskId }, ['task', 'run', 'ask']);
  const runs = useQuery('run.list', { taskId, limit: 50 }, ['run']);
  // The event log is the only place that says which verifier runs were plan checks.
  const hist = useQuery('task.history', { id: taskId, limit: 50 }, ['task', 'run']);
  const [picked, setPicked] = useState<string | null>(null);

  if (got.error !== undefined) {
    return (
      <div className="page-pad">
        <ErrorLine error={got.error} />
        <a href="#/">Back to tasks</a>
      </div>
    );
  }
  const task = got.data?.task;
  if (task === undefined) return <div className="page-pad muted">Loading…</div>;

  const runList = runs.data?.items ?? [];
  const planChecks = planCheckRuns(hist.data?.items ?? [], runList);
  const live = runList.find(isLive);
  // Default to the live run, else the newest.
  const selected = runList.find((r) => r.id === picked) ?? live ?? runList[0];

  return (
    <div className="task-detail">
      <TaskHeader task={task} liveRun={live} />
      <div className="detail-body">
        <div className="detail-left">
          <OpenAsks taskId={task.id} />
          <Verdict task={task} />
          <Section title="Acceptance">
            <p className="prose">{task.acceptance === '' ? '—' : task.acceptance}</p>
          </Section>
          <Deps blockers={got.data?.blockers ?? []} blocks={got.data?.blocks ?? []} />
          <Subtasks task={task} />
          <Artifacts task={task} />
          <PlanPanel key={`plan-${task.id}`} task={task} />
          <CodePanels key={task.id} task={task} />
          <History taskId={task.id} />
        </div>
        <div className="detail-right">
          <h2 className="section-title">Runs of this task</h2>
          <ErrorLine error={runs.error} />
          <RunsTable
            runs={runList}
            selectedId={selected?.id ?? null}
            onSelect={setPicked}
            draft={task.phase === 'draft'}
            planChecks={planChecks}
          />
          {selected === undefined ? null : <TerminalPane run={selected} />}
          <BrowserPane key={`browser-${task.id}`} taskId={task.id} />
        </div>
      </div>
    </div>
  );
}

function TaskHeader(props: { task: TaskNode; liveRun: Run | undefined }) {
  const { task, liveRun } = props;
  const start = useMutation('run.start');
  const stop = useMutation('run.stop');
  const update = useMutation('task.update');

  const runIt = () => void start.mutate({ taskId: task.id });
  const stopIt = () => {
    if (liveRun === undefined) return;
    void stop.mutate(
      { id: liveRun.id },
      {
        title: 'Stop this run?',
        body: `Run ${shortId(liveRun.id)} on "${task.title}" gets a graceful exit, then is killed.`,
        action: 'Stop run',
      },
    );
  };

  useHotkeys({
    r: () => {
      if (liveRun === undefined && !start.pending && task.phase !== 'draft') runIt();
    },
  });

  return (
    <header className="detail-head">
      <div className="state-line">
        <span className={`dot ${displayTone(task.displayState)}`} />
        <span className={`tone-${displayTone(task.displayState)}`}>
          {DISPLAY_LABEL[task.displayState]}
        </span>
        <span className="muted">
          · {task.model ?? 'default model'}
          {task.effort === null ? '' : ` · ${task.effort}`}
          {task.size === null ? '' : ` · size ${task.size}`}
          {task.badges.costUsd === 0 ? null : (
            <span title="All runs on this task and its subtasks (leaders and verifiers included); in brackets, this task's own runs">
              {' · '}
              {cost({ costUsd: task.badges.costUsd, costIsEstimate: task.badges.costIsEstimate })}
              {task.badges.ownCostUsd === task.badges.costUsd
                ? ''
                : ` (own ${cost({ costUsd: task.badges.ownCostUsd, costIsEstimate: task.badges.costIsEstimate })})`}
            </span>
          )}{' '}
          · created {clock(task.createdAt)} · <span className="mono">{shortId(task.id)}</span>
        </span>
      </div>
      <div className="title-row">
        <h1>{task.title}</h1>
        <div className="actions">
          {/* A draft is approved first (Plan below), never run by hand: both showed side by side on the Mac mini. */}
          {task.phase === 'draft' && liveRun === undefined ? null : liveRun === undefined ? (
            <button className="btn primary" disabled={start.pending} onClick={runIt}>
              <Emoji e="🚀" />
              Run <Kbd>r</Kbd>
            </button>
          ) : (
            <button className="btn danger" disabled={stop.pending} onClick={stopIt}>
              <Emoji e="🛑" />
              Stop run
            </button>
          )}
          {task.intent === 'done' ? null : (
            <button
              className="btn"
              disabled={update.pending}
              onClick={() =>
                void update.mutate({
                  id: task.id,
                  expectVersion: task.version,
                  patch: { intent: 'done' },
                })
              }
            >
              <Emoji e="✅" />
              Mark done
            </button>
          )}
        </div>
      </div>
      <TaskActions task={task} />
      <p className="prose brief">{task.brief === '' ? 'No brief yet.' : task.brief}</p>
      <ErrorLine error={start.error ?? stop.error ?? update.error} />
    </header>
  );
}

function Section(props: { title: string; children: ReactNode }) {
  return (
    <section className="detail-section">
      <h2 className="section-title">{props.title}</h2>
      {props.children}
    </section>
  );
}

const VERDICT_TONE = { pass: 'ok', partial: 'warn', fail: 'bad' } as const;

/** The newest verdict (§5.3) and a way to check again; the failure itself is in the open ask. */
function Verdict(props: { task: TaskNode }) {
  const verify = useMutation('task.verify');
  const v = props.task.verdict;
  return (
    <Section title="Verification">
      {v === null ? (
        <p className="empty">Not verified yet.</p>
      ) : (
        <p className="verdict">
          <span className={`tone-${VERDICT_TONE[v.result]}`}>
            {v.result.toUpperCase()}
            {v.passed !== null && v.total !== null ? ` ${v.passed}/${v.total}` : ''}
          </span>{' '}
          <span className="muted">
            · {v.stage === 'commands' ? 'verify commands' : 'verifier'} · {clock(v.createdAt)}
          </span>
        </p>
      )}
      <button
        className="btn"
        disabled={verify.pending}
        onClick={() => void verify.mutate({ id: props.task.id })}
      >
        <Emoji e="🔍" />
        {v === null ? 'Verify' : 'Verify again'}
      </button>
      <ErrorLine error={verify.error} />
    </Section>
  );
}

function OpenAsks(props: { taskId: string }) {
  const asks = useQuery('ask.list', { taskId: props.taskId, state: 'open' }, ['ask']);
  const items = asks.data?.items ?? [];
  if (items.length === 0) return null;
  return (
    <>
      {items.map((a) => (
        <div key={a.id} className="open-question">
          <div className="kind tone-warn">
            Open question · {age(a.createdAt)} · for {a.routeTo}
          </div>
          <p className="body">{a.body}</p>
          <a href="#/">Answer in Needs you</a>
        </div>
      ))}
    </>
  );
}

function Deps(props: { blockers: readonly string[]; blocks: readonly string[] }) {
  if (props.blockers.length === 0 && props.blocks.length === 0) return null;
  const link = (id: string) => (
    <a key={id} className="mono" href={`#/task/${id}`}>
      {shortId(id)}
    </a>
  );
  return (
    <Section title="Dependencies">
      {props.blockers.length > 0 ? <p>Waits on {props.blockers.map(link)}</p> : null}
      {props.blocks.length > 0 ? <p>Unblocks {props.blocks.map(link)}</p> : null}
    </Section>
  );
}

function Subtasks(props: { task: TaskNode }) {
  const sub = useQuery(
    'task.tree',
    props.task.childCount > 0 ? { rootId: props.task.id, depth: 1 } : null,
    ['task', 'run'],
  );
  if (props.task.childCount === 0) return null;
  const children = sub.data?.nodes.filter((n) => n.parentId === props.task.id) ?? [];
  return (
    <Section title={`Subtasks · ${props.task.badges.done}/${props.task.badges.total} done`}>
      <ul className="subtasks">
        {children.map((c) => (
          <li key={c.id}>
            <span className={`dot ${displayTone(c.displayState)}`} />
            <a href={`#/task/${c.id}`}>{c.title}</a>
            <span className={`tone-${displayTone(c.displayState)} push`}>
              {DISPLAY_LABEL[c.displayState]}
            </span>
          </li>
        ))}
      </ul>
    </Section>
  );
}

function History(props: { taskId: string }) {
  const hist = useQuery('task.history', { id: props.taskId, limit: 50 }, ['task', 'run']);
  const items = hist.data?.items ?? [];
  return (
    <Section title="Event log">
      {items.length === 0 ? <p className="empty">Nothing yet.</p> : null}
      <ol className="event-log">
        {[...items].reverse().map((e) => (
          <li key={e.seq}>
            <span className="mono muted">{clock(e.ts)}</span> <span>{e.text}</span>
          </li>
        ))}
      </ol>
    </Section>
  );
}
