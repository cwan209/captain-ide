//! Which run ends and task changes are news for Captain (TS `domains/captain/news.ts`).

use std::collections::{HashMap, HashSet};

use captain_core::{Run, RunRole, RunState, TaskIntent, TaskNode, TaskPhase};

/// Progress in this task's tree is someone else's to follow: a draft tree (only plan checkers run
/// there, and their result comes as its own message), an approved tree with subtasks that a leader
/// or the scheduler drives, or a one-step plan the scheduler runs. Every worker exit, verify and
/// subtask done there woke Captain for a turn that said "nothing for me to do", 13 times in one
/// tree (M4 acceptance, 12/17).
#[must_use]
#[allow(clippy::implicit_hasher)]
pub fn quiet_tree(
    nodes: &HashMap<String, TaskNode>,
    task_id: &str,
    scheduler_on: bool,
    approved_from_draft: impl Fn(&str) -> bool,
) -> bool {
    let mut root = nodes.get(task_id);
    let mut seen: HashSet<&str> = HashSet::new();
    while let Some(r) = root {
        let Some(parent) = r.task.parent_id.as_deref() else {
            break;
        };
        if !seen.insert(r.task.id.as_str()) {
            break;
        }
        root = nodes.get(parent);
    }
    let Some(root) = root else { return false };
    if root.task.phase == TaskPhase::Draft {
        return true;
    }
    let top = root.task.id.as_str();
    let has_subtasks = nodes.values().any(|n| {
        n.task.parent_id.as_deref() == Some(top)
            && n.task.archived_at.is_none()
            && n.task.intent != TaskIntent::Cancelled
    });
    if has_subtasks {
        return root.task.leader_run_id.is_some() || scheduler_on;
    }
    // A one-step plan (^b c, y y) is run by the scheduler like a subtask (§13): same noise.
    scheduler_on && approved_from_draft(top)
}

/// What Captain reads when a task changes state. The person's 标为卡住 pauses the tree (#663);
/// Captain read a plain "is now blocked" as a problem and asked them what to do about it (#670).
#[must_use]
pub fn task_news(what: &str, intent: &str, actor: &str, by: &str) -> String {
    if intent == "blocked" && actor == "user" {
        return format!(
            "Task {what} was paused by the person (blocked): its runs and its subtasks' stop and nothing in it starts until they set it back to todo. That is their choice: do not ask them about it. No reply needed."
        );
    }
    if intent == "blocked" && actor.starts_with("run:") {
        return format!(
            "Task {what} is now blocked (by {by}): it is not done. The person gets the worker's reason on a card in Needs you: do not ask them about it again or retell it. If a permission was denied, they denied it themselves. No reply needed."
        );
    }
    format!("Task {what} is now {intent} (by {by}).")
}

/// News that ends by saying so: a pause by the person, a block with its own card, a deleted task.
/// One that asks for a word to the person in some case ends otherwise.
#[must_use]
pub fn needs_no_answer(news: &str) -> bool {
    news.ends_with("No reply needed.")
}

/// Signals of a run killed before it ever ran.
const NEVER_RAN: &[&str] = &["spawn_failed", "reconciler:never_started"];

/// A run that ended the way runs end when their work is over or the daemon replaced it, so nobody
/// needs Captain to act. A worker or leader that left with its task still open, a spawn that
/// failed or an interrupted run is news.
#[must_use]
pub fn routine_end(run: &Run, task_intent: Option<TaskIntent>) -> bool {
    if run.state == RunState::Killed {
        return !NEVER_RAN.contains(&run.last_signal.as_deref().unwrap_or(""));
    }
    if run.state != RunState::Exited {
        return false;
    }
    if run.role == RunRole::Verifier {
        return true;
    }
    matches!(
        task_intent,
        Some(TaskIntent::Verify | TaskIntent::Done | TaskIntent::Cancelled)
    )
}

#[cfg(test)]
mod tests {
    use super::{needs_no_answer, task_news};

    #[test]
    fn the_persons_block_reads_as_a_pause_that_needs_no_reply() {
        let paused = task_news("t_1 \"x\"", "blocked", "user", "user");
        assert!(paused.contains("paused by the person"), "{paused}");
        assert!(needs_no_answer(&paused));
        let agent = task_news("t_1 \"x\"", "blocked", "run:r_1", "run r_1");
        assert!(needs_no_answer(&agent));
        assert!(agent.contains("is now blocked (by run r_1): it is not done"));
        assert!(agent.contains("do not ask them about it again"));
        assert!(agent.contains("they denied it themselves"), "{agent}");
        let done = task_news("t_1 \"x\"", "done", "run:r_1", "run r_1");
        assert!(!needs_no_answer(&done));
        assert_eq!(done, "Task t_1 \"x\" is now done (by run r_1).");
    }
}
