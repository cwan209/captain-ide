-- Comments on a task's diff (protocol 1.42): the lines a `code` thread is on, as JSON
-- {path, side, line, endLine}; NULL on every other thread.
ALTER TABLE comment_threads ADD COLUMN code TEXT;
