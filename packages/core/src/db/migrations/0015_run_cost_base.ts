/**
 * #182: a resumed Claude session reports a running total that carries on from the process before
 * it, and runs stored that total, so a run's cost included its session's earlier spend and summing
 * runs counted it twice. A run now stores only what it spent; `cost_base_usd` is the session's
 * spend before it, taken off the reported total (internal, never on the wire).
 *
 * Existing rows held totals: each one's base is the highest total of the same session's earlier
 * runs, unless its own total is lower (Claude did not restore the session, so it started from 0).
 */
export const sql = /* sql */ `
ALTER TABLE runs ADD COLUMN cost_base_usd REAL;

UPDATE runs SET cost_base_usd = prev.usd, cost_usd = runs.cost_usd - prev.usd
FROM (
  SELECT id, max(cost_usd) OVER (
    PARTITION BY session_ref ORDER BY created_at, id
    ROWS BETWEEN UNBOUNDED PRECEDING AND 1 PRECEDING
  ) AS usd
  FROM runs WHERE session_ref IS NOT NULL AND cost_usd IS NOT NULL
) AS prev
WHERE prev.id = runs.id AND prev.usd IS NOT NULL AND runs.cost_usd >= prev.usd;
`;
