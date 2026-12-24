//! Closes the card about work that could not land or be sent once it has: the person ran the command the card
//! ends in, and nothing told Captain, so the card stayed (exploratory X6 retest, 12/22). Git has no
//! event for a merge by hand, so the open cards are looked at again every few seconds.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use captain_core::domains::asks::DismissParams;
use captain_core::domains::worktrees::MergedParams;
use captain_core::{Ask, AskKind, AskListParams, AskState, TaskIntent};
use captain_protocol::CaptainError;

use super::unverified::is_offer;
use super::{ShipTrees, left_open, pr_question, sent_by_hand, submodules};
use crate::domains::git::cmd::{git, git_ok};
use crate::domains::git::land::{NO_HOST, RETRIED};
use crate::domains::git::worktrees::lock_for;

const EVERY: Duration = Duration::from_secs(5);
/// Why a card about a half updated checkout is closed.
const RETRYING: &str = "the checkout is in order again, so Quoll tries again";

impl ShipTrees {
    pub(super) fn watch_cards(self: &Arc<Self>) {
        let me = Arc::downgrade(self);
        let shutdown = self.rt.shutdown.clone();
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(EVERY);
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                tokio::select! {
                    () = shutdown.cancelled() => break,
                    _ = tick.tick() => {}
                }
                let Some(me) = me.upgrade() else { break };
                me.send_waiting(std::time::Instant::now());
                me.put_checkouts_right().await;
                if let Err(e) = me.close_settled_cards().await {
                    tracing::warn!(error = %e, "could not look at the cards of unlanded work");
                }
            }
        });
    }

    /// An unfinished landing left a checkout half updated: a daemon stop (the next landing there may
    /// be days away), or something that has to go first, like a lock the person removes.
    pub(super) async fn put_checkouts_right(&self) {
        for repo in self.worktrees.cut_off() {
            // A landing under way has its note there too.
            let turn = lock_for(&self.landing, &repo.display().to_string());
            let Ok(held) = turn.try_lock() else { continue };
            let left = self.worktrees.put_right(&repo).await;
            drop(held);
            if let Err(left) = left {
                tracing::debug!(repo = %repo.display(), ?left, "a checkout is still half updated");
            }
        }
    }

    pub(super) async fn close_settled_cards(self: &Arc<Self>) -> Result<(), CaptainError> {
        let open = self.store.query(|c| {
            c.ask_all(&AskListParams {
                state: Some(AskState::Open),
                route_to: Some("user".into()),
                ..AskListParams::default()
            })
        })?;
        let about_work = |a: &Ask| {
            a.kind == AskKind::Event
                && (is_offer(a) || a.text().contains(NO_HOST) || sent_by_hand::is_card(a))
        };
        for ask in open {
            let submodule = submodules::is_card(&ask);
            let offered = pr_question::offered(&ask);
            if !submodule && offered.is_none() && !about_work(&ask) {
                continue;
            }
            let settled = if submodule {
                self.submodule_settled(&ask).await
            } else if let Some(pr) = &offered {
                self.store.query(|c| pr_question::settled(c, pr))
            } else {
                self.settled_since(&ask).await
            };
            // One that cannot be looked at (its repository is gone) must not keep the others open.
            match settled {
                Ok(Some(why)) => {
                    let again = (why == RETRYING).then(|| ask.task_id.clone()).flatten();
                    let p = DismissParams {
                        id: ask.id,
                        reason: Some(why.into()),
                    };
                    self.store
                        .command_as("system", |c, ctx| c.ask_dismiss(ctx, &p))?;
                    if let Some(id) = again {
                        self.begun(&id);
                        if let Err(e) = self.ship(&id).await {
                            tracing::error!(task = id, error = %e, "shipping a finished tree failed");
                        }
                        self.look_how_it_lands(&id).await;
                    }
                }
                Ok(None) if offered.is_some() => {}
                Ok(None) => {
                    if let Err(e) = self.name_again(&ask).await {
                        tracing::debug!(ask = ask.id, error = %e, "could not look at unfinished subtasks");
                    }
                }
                Err(e) => {
                    tracing::debug!(ask = ask.id, error = %e, "could not look at unlanded work");
                }
            }
        }
        Ok(())
    }

    /// Why the card has nothing left to ask, if so.
    async fn settled_since(&self, ask: &Ask) -> Result<Option<&'static str>, CaptainError> {
        let Some(id) = &ask.task_id else {
            return Ok(None);
        };
        let task = self.store.query(|c| c.task_get(id))?.task.task;
        if task.intent != TaskIntent::Done {
            return Ok(Some("its task is open again"));
        }
        let Some(rec) = self.store.query(|c| c.worktree_for_task(id))? else {
            return Ok(None);
        };
        let repo = Path::new(&rec.repo);
        if left_open::is_card(ask) {
            let left = self.left_open(&task, repo).await?;
            return Ok(left.is_none().then_some("nothing is left behind any more"));
        }
        if !is_offer(ask) && !ask.text().contains(NO_HOST) {
            return self.sent_by_hand(ask, &task, repo).await;
        }
        let opts = self.worktrees.git_options(repo);
        let (branch, base) = (
            self.worktrees.branch_of(id),
            self.worktrees.default_branch(repo).await,
        );
        let (tip, main) = (format!("refs/heads/{branch}"), format!("refs/heads/{base}"));
        let inside = ["merge-base", "--is-ancestor", &tip, &main];
        if Box::pin(git(repo, &inside, &opts)).await.code != 0 {
            if is_offer(ask) {
                return self.offer_settled(ask, &task, repo).await;
            }
            let retried = ask.text().contains(RETRIED) && !self.worktrees.is_cut_off(repo);
            return Ok(retried.then_some(RETRYING));
        }
        let p = MergedParams {
            task_id: id.clone(),
            merged_sha: Box::pin(git_ok(repo, &["rev-parse", &main], &opts)).await?,
        };
        self.store
            .command_as("system", |c, ctx| c.worktree_merged(ctx, &p))?;
        self.note(id, format!("Merged by hand: {branch} is on {base} now."))?;
        Ok(Some("its work was merged by hand"))
    }
}
