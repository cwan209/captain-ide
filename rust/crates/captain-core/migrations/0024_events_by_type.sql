-- Costs of deleted tasks, an agent's task count and others look events up by type; without this each
-- read the whole log: with 150,000 events a tree of two took over 70 s instead of 9.
CREATE INDEX events_type ON events(type, seq);
