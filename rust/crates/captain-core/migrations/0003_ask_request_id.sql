
ALTER TABLE asks ADD COLUMN request_id TEXT;
CREATE INDEX asks_request ON asks(run_id, request_id) WHERE request_id IS NOT NULL;
