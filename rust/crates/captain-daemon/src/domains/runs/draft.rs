//! Work on a plan starts when the person approves it (§11). They may start a draft themselves; an
//! agent or an outside client may not, or the approval would mean nothing.

use captain_core::{RunRole, Task, TaskPhase};
use captain_protocol::{CaptainError, ErrorCode, Role};

use crate::store::Store;

/// Deeper than any real tree: a cycle in bad data must not hang a run start.
const MAX_DEPTH: usize = 64;

/// `task` or the nearest task above it that is still a draft. A subtask can be made approved under
/// a draft, so its own phase is not the whole answer.
fn draft_at_or_above(store: &Store, task: &Task) -> Result<Option<String>, CaptainError> {
    let mut at = task.clone();
    for _ in 0..MAX_DEPTH {
        if at.phase == TaskPhase::Draft {
            return Ok(Some(at.id));
        }
        let Some(parent) = at.parent_id else {
            return Ok(None);
        };
        at = store.query(|c| c.task_get(&parent))?.task.task;
    }
    Ok(None)
}

/// Whether `caller` may start a run of `role` on `task` as far as its plan goes. Captain starts the
/// leader of a draft top-level task: that is what writes the plan.
pub fn may_start(
    store: &Store,
    task: &Task,
    role: RunRole,
    caller: Role,
) -> Result<(), CaptainError> {
    let writes_plan =
        caller == Role::Captain && role == RunRole::Leader && task.parent_id.is_none();
    if caller == Role::User || writes_plan {
        return Ok(());
    }
    let Some(draft) = draft_at_or_above(store, task)? else {
        return Ok(());
    };
    let hint = if caller == Role::Captain {
        "wait until the person approves it; `--role leader` on the top-level task has its plan written"
    } else {
        "wait until the person approves it"
    };
    Err(CaptainError::new(
        ErrorCode::Forbidden,
        format!(
            "{draft} is still a draft: only the person can start work on it before it is approved"
        ),
    )
    .with_hint(hint))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::testkit::{create, runtime, store};
    use serde_json::json;

    #[tokio::test]
    async fn only_the_person_starts_a_draft_and_captain_its_leader() {
        let s = store(&runtime());
        let root = create(&s, json!({"title": "Plan", "phase": "draft"}));
        let leaf = create(&s, json!({"title": "Part", "parentId": root.id}));
        assert_eq!(leaf.phase, TaskPhase::Draft);
        let early = create(
            &s,
            json!({"title": "Early", "parentId": root.id, "phase": "approved"}),
        );
        let ready = create(&s, json!({"title": "Ready", "phase": "approved"}));
        let ok = |t: &Task, role, who| may_start(&s, t, role, who).is_ok();
        for t in [&root, &leaf, &early, &ready] {
            assert!(ok(t, RunRole::Worker, Role::User));
        }
        for who in [Role::Captain, Role::Leader, Role::External] {
            for t in [&root, &leaf, &early] {
                assert!(!ok(t, RunRole::Worker, who), "{who:?} {}", t.title);
                assert!(!ok(t, RunRole::Verifier, who), "{who:?} {}", t.title);
            }
            assert!(ok(&ready, RunRole::Worker, who));
            assert!(ok(&ready, RunRole::Leader, who));
        }
        assert!(ok(&root, RunRole::Leader, Role::Captain));
        assert!(!ok(&leaf, RunRole::Leader, Role::Captain));
        assert!(!ok(&root, RunRole::Leader, Role::External));
    }
}
