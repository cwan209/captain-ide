import { useQuery } from '../../api/useQuery.ts';
import { cost, tokens } from '../../shared/format.ts';
import { UsageMeter } from '../../shared/ui/UsageMeter.tsx';

/** Is Captain running, how full is its context, what has it cost (design home, left column). */
export function CaptainStatus() {
  const runs = useQuery('run.list', { live: true, limit: 50 }, ['run']);
  const captain = runs.data?.items.find((r) => r.role === 'captain') ?? null;
  return (
    <section className="home-card captain-status" aria-label="Captain status">
      <h2 className="section-title">Captain</h2>
      {captain === null ? (
        <p className="muted">{runs.data === undefined ? '…' : 'Not running.'}</p>
      ) : (
        <dl className="kv">
          <dt>state</dt>
          <dd className="mono">{captain.state}</dd>
          <dt>ctx</dt>
          <dd>
            <UsageMeter pct={captain.ctxPct} />
            {captain.ctxTokens === null ? null : (
              <span className="mono muted"> {tokens(captain.ctxTokens)}</span>
            )}
          </dd>
          <dt>cost</dt>
          <dd className="mono">{cost(captain)}</dd>
        </dl>
      )}
    </section>
  );
}
