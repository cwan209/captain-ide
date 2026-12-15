import type { TaskBadges } from '@captain/protocol';

/** Child questions and failures roll up onto the parent (design DECISIONS §1). */
export function Badges(props: { badges: TaskBadges }) {
  const { asksForUser, failed } = props.badges;
  return (
    <>
      {asksForUser > 0 ? (
        <span className="badge warn">
          {asksForUser} {asksForUser === 1 ? 'ask' : 'asks'} you
        </span>
      ) : null}
      {failed > 0 ? <span className="badge bad">{failed} FAIL</span> : null}
    </>
  );
}

export function ChildProgress(props: { badges: TaskBadges }) {
  const { total, done } = props.badges;
  if (total === 0) return <span className="muted">—</span>;
  const pct = Math.round((done / total) * 100);
  return (
    <span className="progress" title={`${done} of ${total} subtasks done`}>
      <span className="mono">
        {done}/{total}
      </span>
      <span className="bar">
        <span className="fill" style={{ width: `${pct}%` }} />
      </span>
    </span>
  );
}
