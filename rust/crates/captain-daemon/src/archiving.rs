//! Tasks being archived. An archive first stops the agents, up to several seconds each, and only
//! then marks the tasks: a check that passed in that time made the task done and landed it, and a
//! second verifier was started beside (exploratory V5, 12/22). Checks wait here until the archive
//! is through; one that failed lets them go on where they were.
//!
//! The same kind of hold says which finished subtasks are still being merged into their tree
//! (`Runtime::joining`): the whole is checked after that.

use std::collections::HashMap;

use tokio::sync::watch;

#[derive(Debug, Clone)]
pub struct Archiving(watch::Sender<HashMap<String, u32>>);

impl Default for Archiving {
    fn default() -> Self {
        Self(watch::Sender::new(HashMap::new()))
    }
}

impl Archiving {
    /// Holds these tasks until the guard is dropped, however the work ends.
    #[must_use]
    pub fn hold(&self, tasks: Vec<String>) -> Held {
        self.0.send_modify(|held| {
            for t in &tasks {
                *held.entry(t.clone()).or_default() += 1;
            }
        });
        Held {
            of: self.clone(),
            tasks,
        }
    }

    #[must_use]
    pub fn holds(&self, task: &str) -> bool {
        self.0.borrow().contains_key(task)
    }

    /// Waits until no archive holds the task. Whether one did.
    pub async fn over(&self, task: &str) -> bool {
        let mut rx = self.0.subscribe();
        let held = rx.borrow().contains_key(task);
        if held {
            let _ = rx.wait_for(|h| !h.contains_key(task)).await;
        }
        held
    }
}

#[derive(Debug)]
pub struct Held {
    of: Archiving,
    tasks: Vec<String>,
}

impl Drop for Held {
    fn drop(&mut self) {
        self.of.0.send_modify(|held| {
            for t in &self.tasks {
                if let Some(n) = held.get_mut(t) {
                    *n -= 1;
                    if *n == 0 {
                        held.remove(t);
                    }
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::Archiving;

    #[tokio::test]
    async fn a_check_waits_until_every_archive_of_its_task_is_through() {
        let a = Archiving::default();
        assert!(!a.over("t_1").await);
        let one = a.hold(vec!["t_1".into(), "t_2".into()]);
        let two = a.hold(vec!["t_1".into()]);
        drop(one);
        assert!(!a.over("t_2").await);
        let still = tokio::time::timeout(Duration::from_millis(20), a.over("t_1")).await;
        assert!(still.is_err(), "the second archive holds it");
        let (held, ()) = tokio::join!(a.over("t_1"), async { drop(two) });
        assert!(held);
    }
}
