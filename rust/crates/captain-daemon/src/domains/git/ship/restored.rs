//! A done task back from the archive. Archiving closed its cards, the one that says its work is not
//! delivered among them, and restoring brought none back: the task looked finished (exploratory test
//! 12/23).

use captain_core::domains::asks::TASK_ARCHIVED;
use captain_core::{Ask, AskState};
use captain_protocol::{AskReason, CaptainError};

use super::ShipTrees;
use crate::events::Committed;

/// Tasks taken out of the archive.
pub(super) fn restored(batch: &Committed) -> Vec<String> {
    batch
        .0
        .iter()
        .filter(|e| e.json.get("type").and_then(|v| v.as_str()) == Some("task.unarchived"))
        .filter_map(|e| e.json.pointer("/payload/ids")?.as_array())
        .flatten()
        .filter_map(|id| id.as_str().map(str::to_owned))
        .collect()
}

fn closed_by_archive(ask: &Ask) -> bool {
    ask.state == AskState::Dismissed && ask.close_reason.as_deref() == Some(TASK_ARCHIVED)
}

/// Whether the person has this card, or had it since the task was done at `since` and dealt with it.
pub(super) fn still_told(ask: &Ask, since: &str) -> bool {
    ask.state == AskState::Open || (ask.created_at.as_str() >= since && !closed_by_archive(ask))
}

impl ShipTrees {
    /// Ships or offers the work again whose card the archive closed.
    pub(super) async fn restored(&self, id: &str) -> Result<(), CaptainError> {
        let Some((task, ..)) = self.finished_tree(id)? else {
            return Ok(());
        };
        let since = self.done_since(&task)?;
        let lost = self.asks_of(&task)?.iter().any(|a| {
            closed_by_archive(a)
                && a.created_at >= since
                && (a.is_for(AskReason::WorkOffered) || a.is_for(AskReason::WorkNotDelivered))
        });
        if lost {
            self.ship(id).await?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use captain_core::domains::tasks::IdParams;
    use serde_json::json;

    use super::super::landing::tests::Setup;
    use super::super::unverified::MERGE;
    use crate::testkit::create;

    #[tokio::test]
    async fn the_card_about_undelivered_work_comes_back_with_the_task() {
        let s = Setup::new();
        let t = s.work("a", "a.txt", "a\n").await;
        s.done_by_hand(&t).await;
        let quiet = create(&s.st, json!({"title": "nothing made"}));
        s.done_by_hand(&quiet).await;
        for id in [&t.id, &quiet.id] {
            let p = IdParams::new(id.clone());
            s.st.command_as("user", |c, ctx| c.task_archive(ctx, &p))
                .unwrap();
            assert!(s.open_cards().is_empty());
            let head = s.st.query(captain_core::Core::last_seq).unwrap();
            s.st.command_as("user", |c, ctx| c.task_unarchive(ctx, &p))
                .unwrap();
            let head = u64::try_from(head).unwrap();
            let events = crate::domains::heard::since(&s.st, head, "task").unwrap();
            assert_eq!(super::restored(&events), std::slice::from_ref(id));
            s.ship.restored(id).await.unwrap();
            s.ship.restored(id).await.unwrap();
            assert_eq!(s.open_cards().len(), usize::from(*id == t.id));
            if *id == t.id {
                s.answer(MERGE).await;
                assert_eq!(s.on_main("a.txt"), "a");
            }
        }
    }
}
