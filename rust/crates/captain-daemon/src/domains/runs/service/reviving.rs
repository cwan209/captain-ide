//! Two messages must not resume one session twice, so those to one task take turns. Those to
//! other tasks do not wait: a start can take minutes (dependencies installed in a new worktree),
//! and one turn for all kept every message of the person waiting that long (exploratory C33,
//! 12/24).

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use tokio::sync::OwnedMutexGuard;

use crate::own_lock::lock;

/// Whose turn it is to resume an agent, by task.
#[derive(Debug, Default)]
pub(super) struct Reviving(Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>);

impl Reviving {
    pub(super) async fn turn(&self, task_id: &str) -> OwnedMutexGuard<()> {
        let turn = {
            let mut all = lock(&self.0);
            // Only this map still knows them: nobody holds or awaits a turn.
            all.retain(|_, t| Arc::strong_count(t) > 1);
            Arc::clone(all.entry(task_id.to_owned()).or_default())
        };
        turn.lock_owned().await
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use tokio::time::timeout;

    use super::*;

    #[tokio::test(start_paused = true)]
    async fn only_messages_to_the_same_task_take_turns() {
        let r = Reviving::default();
        let wait = Duration::from_secs(60);
        let first = r.turn("t_a").await;
        let other = timeout(wait, r.turn("t_b")).await;
        assert!(other.is_ok(), "another task's agent does not wait");
        assert!(timeout(wait, r.turn("t_a")).await.is_err());
        drop(first);
        assert!(timeout(wait, r.turn("t_a")).await.is_ok());
    }
}
