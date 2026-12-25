-- What a verifier checks on this task (protocol 1.78): key, own or all; NULL when nobody chose.
ALTER TABLE tasks ADD COLUMN verify TEXT;
