-- Which lessons a task's agents got (protocol 1.69): its page shows them, and every agent of the task
-- gets the same ones.
CREATE TABLE lessons_given (
  task_id TEXT NOT NULL,
  lesson_id TEXT NOT NULL,
  given_at TEXT NOT NULL,
  PRIMARY KEY (task_id, lesson_id)
);
