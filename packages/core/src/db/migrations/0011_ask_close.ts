/** Who closed an ask and why (#103): the reason used to live only in the ask.dismissed event. */
export const sql = /* sql */ `
ALTER TABLE asks ADD COLUMN closed_by TEXT;
ALTER TABLE asks ADD COLUMN close_reason TEXT;
`;
