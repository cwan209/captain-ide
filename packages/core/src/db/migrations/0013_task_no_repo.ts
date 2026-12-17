/**
 * §15.2: a top-level task may work in no repository at all (research, docs, ops). 0 keeps the old
 * meaning: its tree works in `repo`, or in the workspace when that is null.
 */
export const sql = /* sql */ `
ALTER TABLE tasks ADD COLUMN no_repo INTEGER NOT NULL DEFAULT 0;
`;
