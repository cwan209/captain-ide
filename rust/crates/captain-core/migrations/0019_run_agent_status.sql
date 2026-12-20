-- What the agent itself says it is doing (OSC 7501 program status, protocol 1.27): the desktop
-- shows it at once, and the daemon compares it with what hooks told it.
ALTER TABLE runs ADD COLUMN agent_status TEXT CHECK (agent_status IN ('idle', 'working', 'blocked', 'done', 'error'));
ALTER TABLE runs ADD COLUMN agent_status_kind TEXT CHECK (agent_status_kind IN ('permission', 'question', 'auth'));
