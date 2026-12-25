-- Comments on a plan's mockup (protocol 1.75): where a `mockup` thread was written, as JSON
-- {page, hash, at, x, y, width}; NULL on every other thread.
ALTER TABLE comment_threads ADD COLUMN spot TEXT;
