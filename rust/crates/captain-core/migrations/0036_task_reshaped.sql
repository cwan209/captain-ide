-- How a task's size changed after its plan was approved (protocol 1.91): a JSON array of
-- {how, title, why}, oldest first, NULL where nothing was split or merged.
ALTER TABLE tasks ADD COLUMN reshaped TEXT;
