/**
 * §15.1: a workspace may hold several repositories; a top-level task names the one its tree works
 * in. Null keeps the old meaning, the workspace itself.
 */
export const sql = /* sql */ `
ALTER TABLE tasks ADD COLUMN repo TEXT;
`;
