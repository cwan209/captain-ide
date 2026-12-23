//! An agent hands its task over and then writes its result, the words the person reads. A short
//! task's check can pass first: ending the agent there lost the answer for good (real Claude,
//! Mac mini 12/23, 1 task in 4). So the agent of a task that passed may end its turn before it is
//! stopped. One whose task the person finished by hand is cut off at once: that was the point.

use std::sync::Arc;
use std::time::Duration;

use captain_core::{RunState, TaskIntent};
use tokio::time::Instant;

use crate::domains::tasks::decided::by_person;
use crate::runtime::Runtime;
use crate::store::Store;

/// The words take seconds; an agent that goes on longer is doing something else.
pub const LIMIT: Duration = Duration::from_secs(60);
const LOOK: Duration = Duration::from_millis(250);

/// Waits until `run_id` is not in a turn, at most [`LIMIT`]. False when it is no longer to be
/// stopped: the task was reopened, or the person wrote to it, meanwhile.
pub async fn said(rt: &Runtime, store: &Arc<Store>, task_id: &str, run_id: &str) -> bool {
    if store
        .query(|c| by_person(c, task_id))
        .is_ok_and(|person| person)
    {
        return true;
    }
    let start = Instant::now();
    loop {
        // Gone or unreadable: stopping it, as before, does no harm.
        let Ok((intent, state)) = store.query(|c| {
            Ok((
                c.task_get(task_id)?.task.task.intent,
                c.run_get(run_id)?.run.state,
            ))
        }) else {
            return true;
        };
        // Nobody reads the result of a cancelled task.
        if intent == TaskIntent::Cancelled {
            return true;
        }
        if intent != TaskIntent::Done || rt.run_control().is_follow_up(run_id) {
            return false;
        }
        if state != RunState::Working || start.elapsed() >= LIMIT {
            return true;
        }
        tokio::time::sleep(LOOK).await;
    }
}
