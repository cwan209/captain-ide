-- What the plan's pages will look like (protocol 1.73): JSON with the file's hash and its pages, or
-- why there is none. The file itself is in the daemon's home. NULL when nobody said either.
ALTER TABLE plans ADD COLUMN mockup TEXT;
