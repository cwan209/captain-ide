
ALTER TABLE runs ADD COLUMN purpose TEXT CHECK (purpose IN ('plan_check'));
