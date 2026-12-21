-- Answers the asker suggests (protocol 1.29): a JSON array of 2-4 strings, NULL when there are none.
ALTER TABLE asks ADD COLUMN options TEXT;
