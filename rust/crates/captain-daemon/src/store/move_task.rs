//! A task's status, read and changed in one step. Read first and changed after, on a busy machine
//! another change came in between: the update was refused for its version and nobody tried again.

use captain_core::domains::tasks::{TaskPatch, UpdateParams};
use captain_core::{Core, Task, TaskIntent};
use captain_protocol::CaptainError;

use super::Store;

impl Store {
    /// Sets the status `next` picks for the task as it is now. Whether that changed it.
    pub fn move_task(
        &self,
        task_id: &str,
        next: impl FnOnce(&Core, &Task) -> Result<TaskIntent, CaptainError>,
    ) -> Result<bool, CaptainError> {
        let out = self.command_as("system", |c, ctx| {
            let task = c.task_get(task_id)?.task.task;
            let intent = next(c, &task)?;
            let p = UpdateParams {
                id: task.id,
                expect_version: task.version,
                patch: TaskPatch {
                    intent: Some(intent),
                    ..TaskPatch::default()
                },
            };
            c.task_update(ctx, &p)
        })?;
        Ok(out.changed)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    use captain_core::TaskIntent;
    use captain_core::domains::tasks::{TaskPatch, UpdateParams};
    use serde_json::json;

    use crate::testkit::{Harness, create};

    // Read and changed in two steps, about 1 in 50 of these were refused.
    #[tokio::test]
    async fn a_change_at_the_same_moment_does_not_refuse_it() {
        let h = Harness::new(true).await;
        let id = create(&h.store, json!({"title": "t"})).id;
        let over = Arc::new(AtomicBool::new(false));
        let other = {
            let (store, id, over) = (Arc::clone(&h.store), id.clone(), Arc::clone(&over));
            std::thread::spawn(move || {
                let mut n = 0;
                while !over.load(Ordering::Relaxed) {
                    n += 1;
                    store
                        .command_as("user", |c, ctx| {
                            let p = UpdateParams {
                                id: id.clone(),
                                expect_version: c.task_row(&id)?.version,
                                patch: TaskPatch {
                                    title: Some(format!("t{n}")),
                                    ..TaskPatch::default()
                                },
                            };
                            c.task_update(ctx, &p)
                        })
                        .unwrap();
                }
            })
        };
        let moved = (0..1000).all(|n| {
            let to = [TaskIntent::Verify, TaskIntent::Todo][n % 2];
            h.store.move_task(&id, |_, _| Ok(to)).unwrap()
        });
        over.store(true, Ordering::Relaxed);
        other.join().unwrap();
        assert!(moved);
    }
}
