-- A plan written in parts (protocol 1.44): goal, decisions, risks and code as JSON. `prose` holds
-- the same words as Markdown, so comments and older readers keep working on one text.
ALTER TABLE plans ADD COLUMN parts TEXT;
