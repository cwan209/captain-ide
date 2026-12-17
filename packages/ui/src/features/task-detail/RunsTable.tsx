import type { Run } from '@captain/protocol';
import { cost, runLabel, runStateTone, shortId, tokens } from '../../shared/format.ts';

export function RunsTable(props: {
  runs: readonly Run[];
  selectedId: string | null;
  onSelect: (id: string) => void;
  /** A draft has no Run button: it runs once its plan is approved. */
  draft?: boolean;
  /** Verifier-role runs that checked this task's plan rather than its work. */
  planChecks?: ReadonlySet<string>;
}) {
  if (props.runs.length === 0)
    return (
      <p className="empty">
        {props.draft === true
          ? 'No runs yet. A draft runs once its plan is approved.'
          : 'No runs yet. Press Run to start one.'}
      </p>
    );
  return (
    <table className="grid runs">
      <thead>
        <tr>
          <th>Run</th>
          <th>Role</th>
          <th>Model · effort</th>
          <th>State</th>
          <th className="num">Cost</th>
          <th className="num">Tokens</th>
          <th className="num">Ctx</th>
          <th>Diff</th>
        </tr>
      </thead>
      <tbody>
        {props.runs.map((r) => (
          <tr
            key={r.id}
            className={r.id === props.selectedId ? 'row selected' : 'row'}
            aria-selected={r.id === props.selectedId}
            data-run-id={r.id}
            onClick={() => {
              props.onSelect(r.id);
            }}
          >
            <td className="mono">{shortId(r.id)}</td>
            <td className="muted">
              {props.planChecks?.has(r.id) === true || r.purpose === 'plan_check' ? (
                <span title="A reviewer that read this task's split and left findings as comments">
                  plan check
                </span>
              ) : (
                r.role
              )}
            </td>
            <td className="mono">
              {r.model}
              {r.effort === null ? '' : ` · ${r.effort}`}
            </td>
            <td className={`tone-${runStateTone(r)}`}>
              {runLabel(r)}
              {r.takenOver ? <span className="badge warn">taken over</span> : null}
            </td>
            <td className="mono num">{cost(r)}</td>
            <td className="mono num">{tokens(r.tokensIn + r.tokensOut)}</td>
            <td className="mono num">{r.ctxPct === null ? '—' : `${Math.round(r.ctxPct)}%`}</td>
            <td className="mono muted">{r.diffStat ?? '—'}</td>
          </tr>
        ))}
      </tbody>
    </table>
  );
}
