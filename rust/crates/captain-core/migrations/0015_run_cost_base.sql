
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
