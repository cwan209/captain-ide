-- A task may wait for the merge of another's PR (protocol 1.58): 1 while it waits, 0 once it is
-- merged, NULL when done is enough.
ALTER TABLE task_deps ADD COLUMN until_merged INTEGER;
