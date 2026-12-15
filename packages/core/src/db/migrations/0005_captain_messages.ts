/**
 * §11: the Captain dock. One row per input, assistant text, tool call or event; rows of a turn
 * share turn_id. The full stream stays in the run log (the raw view), so body is compact.
 */
export const sql = /* sql */ `
CREATE TABLE captain_messages (
  id         TEXT PRIMARY KEY,
  run_id     TEXT NOT NULL REFERENCES runs(id),
  turn_id    TEXT NOT NULL,
  origin     TEXT NOT NULL CHECK (origin IN ('user', 'agent', 'system', 'captain_say')),
  kind       TEXT NOT NULL CHECK (kind IN ('user_text', 'assistant_text', 'tool_call', 'event')),
  body       TEXT NOT NULL,
  ok         INTEGER,
  created_at TEXT NOT NULL
) STRICT;
CREATE INDEX captain_messages_turn ON captain_messages(turn_id);
`;
