-- The suggested answer an agent goes on with instead of waiting (protocol 1.71). NULL when it waits.
ALTER TABLE asks ADD COLUMN goes_on_with TEXT;
