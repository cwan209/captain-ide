//! Parts that came after the plan was approved, on the person's word. A criterion written with the
//! plan counts the parts it had then: "a PR for each of the four steps" failed for a fifth step
//! the person had added, and the card asked them what to do about their own wish (real Claude,
//! 12/25).

use captain_core::{Core, Task, TaskIntent};
use captain_protocol::CaptainError;

/// What a check reads beside such parts.
pub(in super::super) const COUNTS: &str = "The person can ask for more than the plan had. A criterion that counts the plan's parts, steps or PRs counts them as they were planned: one more part or PR that comes from the person's words, or from a subtask they added, never fails it.";

/// A line for `t`, a task below the checked one, when the person or Quoll for them added it after
/// `approved`, the time the plan was approved.
pub(super) fn line(
    c: &Core,
    t: &Task,
    approved: Option<&str>,
) -> Result<Option<String>, CaptainError> {
    let Some(approved) = approved else {
        return Ok(None);
    };
    if t.intent == TaskIntent::Cancelled {
        return Ok(None);
    }
    let by = c
        .task_past(&t.id)?
        .into_iter()
        .find(|i| i.kind == "task.created" && i.ts.as_str() > approved)
        .map(|i| i.actor);
    Ok(match by.as_deref() {
        Some("user") => Some("The person"),
        Some("captain") => Some("Quoll, for the person,"),
        _ => None,
    }
    .map(|who| {
        format!(
            "- {who} added the subtask “{}” after the plan was approved.",
            t.title
        )
    }))
}

#[cfg(test)]
mod tests {
    use super::super::notes;
    use crate::testkit::Harness;
    use serde_json::json;

    #[tokio::test]
    async fn parts_added_after_the_approval_are_the_persons_words() {
        let h = Harness::new(true).await;
        let create = |by: &'static str, title: &str, parent: Option<&str>, phase: &str| {
            let p = json!({
                "title": title, "brief": "b", "acceptance": "ok", "parentId": parent, "phase": phase,
            });
            let p = serde_json::from_value(p).unwrap();
            let made = h.store.command_as(by, |c, ctx| c.task_create(ctx, &p));
            made.unwrap().task
        };
        let root = create("captain", "root", None, "draft");
        create("user", "planned", Some(&root.id), "draft");
        let before = h.store.query(|c| notes(c, &root.id)).unwrap();
        assert!(before.person.is_empty(), "{:?}", before.person);

        let version = h.store.query(|c| c.task_get(&root.id)).unwrap().task.task;
        let p = json!({"id": root.id, "expectVersion": version.version});
        h.ok("plan.approve", p).await;
        h.rt.clock.advance(1_000);
        create("user", "by hand", Some(&root.id), "approved");
        create("captain", "as asked", Some(&root.id), "approved");
        create("run:r_1", "found by the leader", Some(&root.id), "approved");
        let after = h.store.query(|c| notes(c, &root.id)).unwrap();
        assert_eq!(
            after.person,
            [
                "- The person added the subtask “by hand” after the plan was approved.",
                "- Quoll, for the person, added the subtask “as asked” after the plan was approved.",
            ]
        );
    }
}
