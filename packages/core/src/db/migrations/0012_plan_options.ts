/**
 * #108 plan options: a draft task that stands for one alternative split of its parent. Old rows are
 * ordinary tasks, hence the default.
 */
export const sql = /* sql */ `
ALTER TABLE tasks ADD COLUMN is_option INTEGER NOT NULL DEFAULT 0;
`;
