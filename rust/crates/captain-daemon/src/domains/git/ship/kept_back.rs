//! `git.pullRequest: "off"`: the person's choice that finished work stays on its branch, also where a
//! PR host is missing and it would have been merged. The task showed done and said nothing of it,
//! and once PRs were on again a restart blamed "an earlier Captain" (exploratory 12/23).

use captain_core::TaskIntent;
use captain_protocol::CaptainError;

use super::{ShipTrees, auto_pr};
use crate::domains::workspace_config::PullRequestMode;

/// The desktop app reads this note (`views/task/shipped.rs`).
pub(super) const OFF_NOTE: &str = "Not delivered, git.pullRequest is off: ";

impl ShipTrees {
    /// Says once where the work of a finished task is, when the setting keeps it there.
    pub(super) async fn kept_back(&self, task_id: &str) -> Result<(), CaptainError> {
        // Without the flag nothing is delivered at all (test mode).
        if !self.rt.config.flag("CAPTAIN_AUTO_PR")
            || auto_pr(&self.rt.config) != PullRequestMode::Off
        {
            return Ok(());
        }
        let task = self.store.query(|c| c.task_get(task_id))?.task.task;
        if task.intent != TaskIntent::Done || task.archived_at.is_some() {
            return Ok(());
        }
        let Some(left) = self.undelivered(&task).await? else {
            return Ok(());
        };
        // Its worker may have opened one. Without gh, which such a person may not have, say it.
        if left.host
            && let Ok(Some(_)) = self.pr_of(&left.repo, &left.branch, "all").await
        {
            return Ok(());
        }
        self.note(
            &task.id,
            format!(
                "{OFF_NOTE}{} is not in {}. To deliver it: {}",
                left.branch, left.base, left.how
            ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::super::landing::tests::Setup;
    use super::*;

    fn told(s: &Setup, id: &str) -> usize {
        let p = serde_json::from_value(serde_json::json!({ "id": id })).unwrap();
        let past = s.st.query(|c| c.task_history(&p)).unwrap();
        let notes = past.items.iter().filter(|i| i.text.contains(OFF_NOTE));
        notes.count()
    }

    #[tokio::test]
    async fn work_kept_back_by_the_setting_is_named_once_and_never_merged() {
        let s = Setup::new();
        std::fs::create_dir_all(&s.home).unwrap();
        let config = s.home.join("config.json");
        std::fs::write(&config, r#"{"git":{"pullRequest":"off"}}"#).unwrap();
        let t = s.work("a", "a.txt", "a\n").await;
        s.passed(&t);
        s.ship.ship(&t.id).await.unwrap();
        s.ship.ship(&t.id).await.unwrap();
        assert_eq!(told(&s, &t.id), 1);
        assert!(!s.ws.join("a.txt").exists());
        // On again: the person knows, so a restart brings no card.
        std::fs::remove_file(&config).unwrap();
        assert!(s.ship.undelivered(&t).await.unwrap().is_none());
    }
}
