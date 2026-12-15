/**
 * A permission ask remembers the agent's request it stands for, so the hook that is waiting on it
 * (and nothing else) gets the decision. Internal: not on the wire.
 */
export const sql = /* sql */ `
ALTER TABLE asks ADD COLUMN request_id TEXT;
CREATE INDEX asks_request ON asks(run_id, request_id) WHERE request_id IS NOT NULL;
`;
