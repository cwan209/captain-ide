-- What a task needs of another may be there before that one is done (protocol 1.93): 1 once its
-- worker, or the start of its check, handed that on.
ALTER TABLE task_deps ADD COLUMN handed_on INTEGER;
