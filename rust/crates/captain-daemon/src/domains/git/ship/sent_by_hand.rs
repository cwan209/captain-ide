//! The card about work that could not be pushed, or got no PR, once the person has done that by
//! hand. It stayed, also after the PR was merged (exploratory TQ43, 12/23): `cards.rs` closed only
//! those about landing in a checkout.

use std::path::Path;

use captain_core::{Ask, AskKind, Task};
use captain_protocol::{AskReason, CaptainError};

use super::ShipTrees;
use crate::domains::sources::pr_checks::last_seen;
use crate::domains::subscriptions::pr_links::prs_in;

/// Every card about work that is not where it should be: a task that is open again delivers it when
/// it is done.
pub(super) fn is_card(ask: &Ask) -> bool {
    ask.kind == AskKind::Event && ask.is_for(AskReason::WorkNotDelivered)
}

/// The others name work that is not on the task's branch, or a PR that is wrong: a PR settles
/// nothing there.
fn is_about_sending(ask: &Ask) -> bool {
    is_card(ask)
        && ["Could not push ", ", but gh could not open a PR: "]
            .iter()
            .any(|w| ask.body.contains(w))
}

impl ShipTrees {
    /// Why nothing is left to send for `ask`, if so.
    pub(super) async fn sent_by_hand(
        &self,
        ask: &Ask,
        task: &Task,
        repo: &Path,
    ) -> Result<Option<&'static str>, CaptainError> {
        if !is_about_sending(ask) {
            return Ok(None);
        }
        let mut prs = self.prs_under(&task.id)?;
        // Not those of its subtasks.
        prs.retain(|p| p.task_id == task.id);
        if prs.iter().any(|p| p.created_at > ask.created_at) {
            return Ok(Some("its work has a pull request"));
        }
        let branch = self.worktrees.branch_of(&task.id);
        let default = self.worktrees.default_branch(repo).await;
        if self.is_in(repo, &branch, &default).await {
            return Ok(Some("its work is on the default branch"));
        }
        // Without a PR it still needs one, and a push adds nothing to one that is over: a task taken
        // up again after its merge lost its card, and its work reached nobody (exploratory LD92).
        let open = self.store.query(|c| {
            for (key, _) in prs.iter().flat_map(|p| prs_in(&p.ref_)) {
                if last_seen(c, &key)?.is_some_and(|s| s.state == "OPEN") {
                    return Ok(true);
                }
            }
            Ok::<_, CaptainError>(false)
        })?;
        if open && self.on_origin(repo, &branch, &branch).await {
            return Ok(Some("its branch was pushed"));
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use captain_core::TaskIntent;
    use captain_core::domains::sources::{ObserveParams, ObservedItem};
    use serde_json::json;

    use super::super::landing::tests::Setup;
    use super::super::record_pr;
    use crate::testkit::{set_intent, sh_git};

    #[tokio::test]
    async fn the_card_goes_once_the_person_did_it_or_the_task_is_open_again() {
        let s = Setup::new();
        let mut tasks = Vec::new();
        for name in ["pr", "main", "open", "stays"] {
            let t = s.work(name, &format!("{name}.txt"), "x\n").await;
            set_intent(&s.st, &t.id, TaskIntent::Done);
            let why = "Pushed captain/x, but gh could not open a PR: no login";
            s.ship.ask(&t, why).unwrap();
            // A PR settles nothing here.
            s.ship.ask(&t, "Not merged or pushed: a file").unwrap();
            tasks.push(t);
        }
        let texts = || {
            let all = s.open_cards().into_iter().map(|a| a.body);
            all.collect::<Vec<_>>()
        };
        s.ship.close_settled_cards().await.unwrap();
        assert_eq!(texts().len(), 8);
        s.rt.clock.advance(1_000);
        record_pr(&s.st, &tasks[0].id, "https://github.com/a/b/pull/1");
        sh_git(
            &s.ws,
            &["merge", "-q", "--no-edit", &s.wt.branch_of(&tasks[1].id)],
        );
        set_intent(&s.st, &tasks[2].id, TaskIntent::Todo);
        s.ship.close_settled_cards().await.unwrap();
        let left = texts();
        assert_eq!(left.len(), 4, "{left:?}");
        let has = |t: &str| left.iter().filter(|c| c.contains(t)).count();
        assert_eq!(
            (has("could not open a PR"), has("Not merged or pushed")),
            (1, 3)
        );
    }

    /// Exploratory LD92 (12/24): the card went a second after it came, and nobody heard of the work.
    #[tokio::test]
    async fn a_push_settles_it_only_while_its_pr_is_open() {
        let s = Setup::new();
        let hub = s.home.join("hub.git");
        let hub = hub.to_str().unwrap();
        sh_git(&s.ws, &["clone", "-q", "--bare", ".", hub]);
        sh_git(&s.ws, &["remote", "add", "origin", hub]);
        let source = json!({"name": "gh", "kind": "github-pr"});
        let source = serde_json::from_value(source).unwrap();
        let source =
            s.st.command_as("user", |c, ctx| c.source_add(ctx, &source))
                .unwrap()
                .source
                .id;
        let seen = |state: &str| {
            let p = ObserveParams {
                source: source.clone(),
                items: vec![ObservedItem {
                    key: "a/b#1".into(),
                    snapshot: json!({"state": state}),
                    version: None,
                }],
                changes: Vec::new(),
                keep: Vec::new(),
            };
            s.st.command_as(&format!("source:{source}"), |c, ctx| {
                c.source_observe(ctx, &p)
            })
            .unwrap();
        };
        let t = s.work("again", "again.txt", "x\n").await;
        record_pr(&s.st, &t.id, "https://github.com/a/b/pull/1");
        sh_git(&s.ws, &["push", "-q", "origin", &s.wt.branch_of(&t.id)]);
        set_intent(&s.st, &t.id, TaskIntent::Done);
        s.rt.clock.advance(1_000);
        let why = "Pushed captain/x, but gh could not open a PR: no login";
        s.ship.ask(&t, why).unwrap();
        for (state, left) in [("MERGED", 1), ("CLOSED", 1), ("OPEN", 0)] {
            seen(state);
            s.ship.close_settled_cards().await.unwrap();
            assert_eq!(s.open_cards().len(), left, "{state}");
        }
    }
}
