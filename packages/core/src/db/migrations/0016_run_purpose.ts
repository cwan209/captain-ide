/**
 * #194: a plan check runs as a `verifier` and every surface took it for an acceptance check
 * (验证中, "the verifier run finished"). `purpose` says what such a run is for; null for the rest.
 */
export const sql = /* sql */ `
ALTER TABLE runs ADD COLUMN purpose TEXT CHECK (purpose IN ('plan_check'));
`;
