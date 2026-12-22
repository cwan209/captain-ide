-- One PR per subtask instead of one for the tree (protocol 1.41): NULL when nobody chose.
ALTER TABLE tasks ADD COLUMN pr_per_subtask INTEGER;
