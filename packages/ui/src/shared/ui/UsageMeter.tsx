/** Context fill as a bar and a percentage; warns as it nears auto-compaction. */
export function UsageMeter(props: { pct: number | null }) {
  const { pct } = props;
  if (pct === null) return <span className="mono muted">—</span>;
  const tone = pct >= 85 ? 'bad' : pct >= 65 ? 'warn' : 'ok';
  return (
    <span className={`usage-meter tone-${tone}`} title={`${pct.toFixed(0)}% of context used`}>
      <span className="bar">
        <span className="fill" style={{ width: `${Math.min(100, pct)}%` }} />
      </span>
      <span className="mono">{pct.toFixed(0)}%</span>
    </span>
  );
}
