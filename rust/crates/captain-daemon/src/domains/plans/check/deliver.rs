//! Who deals with a plan check's findings: the leader of the tree, never the person (Luke 12/24:
//! "you need not show me these, let the leader handle them"). The app no longer shows findings, so
//! one that reaches nobody, or that is left open, is lost. A tree without a leader gets one when
//! the person split it by hand; Captain is the fallback for everything else.

use std::sync::Arc;

use captain_adapters::Origin;
use captain_core::domains::tasks::SetLeaderParams;
use captain_core::{Core, Run, RunRole, RunState, TaskIntent, TaskNode, TaskPhase};
use captain_protocol::CaptainError;

use super::{Check, PlanCheck};
use crate::domains::plans::check_text::{findings_hint, handle_steps, open_findings};
use crate::domains::plans::reshape::RESHAPE_LABEL;
use crate::domains::plans::top_of;
use crate::domains::scheduler::took::sized_brief;
use crate::domains::tasks::inherit::model_and_effort;
use crate::run_control::StartRunRequest;

/// How things stood when a check ended.
struct Ended {
    title: String,
    root: Option<TaskNode>,
    leader: Option<Run>,
    /// Findings waiting under the checked task, those of earlier checks too.
    open: usize,
}

impl PlanCheck {
    /// Record the outcome on the checked task and hand the findings to whoever deals with them.
    pub(super) fn finish(self: &Arc<Self>, check: &Check, text: &str) {
        self.note(&check.task_id, text);
        if check.reshape {
            return;
        }
        let (me, check, text) = (Arc::clone(self), check.clone(), text.to_owned());
        tokio::spawn(async move {
            if let Err(err) = me.deliver(&check, &text).await {
                tracing::error!(task = check.task_id, error = %err, "nobody heard how a plan check ended");
            }
            // Only now: a daemon that stops before the findings reached anyone checks again.
            me.saved.forget(&check.task_id);
        });
    }

    async fn deliver(&self, check: &Check, text: &str) -> Result<(), CaptainError> {
        let ended = self.store.query(|c| how_it_ended(c, &check.task_id))?;
        let requester = self.requester_now(&check.requester);
        let head = format!(
            "Plan check of \"{}\" ({}): {text}",
            ended.title, check.task_id
        );
        let draft = ended
            .root
            .as_ref()
            .is_some_and(|r| r.task.phase == TaskPhase::Draft);
        let steps = |leads| handle_steps(&check.task_id, ended.open, check.done, draft, leads);

        let mut told: Option<String> = None;
        if let Some(leader) = &ended.leader {
            let id = leader.id.clone();
            if ended.open > 0 || draft || requester == format!("run:{id}") {
                let message = format!("[capi] {head}\n{}", steps(true));
                if self.send(&id, &message).await {
                    self.expect_handled(&id, ended.open);
                    told = Some(id);
                }
            }
        } else if ended.open > 0
            && let Some(root) = ended.root.as_ref().filter(|r| may_be_led(r))
            && !self.captain_draft(&root.task.id)
        {
            told = self.start_leader(root, &head, &steps(true)).await;
        }

        let captains = self.captain_draft(&check.task_id);
        if told.is_none() && (ended.open > 0 || captains) {
            // Captain may be who asked: this answers it too.
            let message = format!("{head}\n{}", steps(false));
            self.rt.run_control().notify_captain(&message).await?;
            if requester == "captain" {
                return Ok(());
            }
        } else if requester == "captain" {
            let who = if ended.open > 0 {
                "The tree's leader deals with the findings: do not change the tree yourself, and do not list them to the person, who does not see them."
            } else if check.done {
                "If the person asked for this check, tell them that it found nothing."
            } else {
                "It did not finish, so no findings does not mean that the plan is fine. Tell the person that."
            };
            let message = format!("{head}\n{who}");
            return self.rt.run_control().notify_captain(&message).await;
        }
        // Some other run asked, such as the leader of a subtree: it reads the result.
        if let Some(asker) = requester.strip_prefix("run:")
            && told.as_deref() != Some(asker)
        {
            let hint = findings_hint(&check.task_id);
            let message = format!("[capi] {head}\n{hint} Nothing in the tree was changed.");
            self.send(asker, &message).await;
        }
        Ok(())
    }

    /// Whether the message got there (or waits for the run's next turn).
    async fn send(&self, run: &str, message: &str) -> bool {
        let sent = self
            .rt
            .run_control()
            .send_to_run(run, message, Origin::System)
            .await;
        if let Err(err) = &sent {
            tracing::warn!(run, error = %err, "could not tell a run how a plan check ended");
        }
        sent.is_ok()
    }

    /// The person split this task by hand and nobody leads it yet. `None` when none could start.
    async fn start_leader(&self, root: &TaskNode, head: &str, steps: &str) -> Option<String> {
        match self.try_start_leader(root, head, steps).await {
            Ok(run) => Some(run),
            Err(err) => {
                // The scheduler may have started one at the same moment: then it is that one's.
                let id = &root.task.id;
                let now = self.store.query(|c| how_it_ended(c, id));
                if let Ok(Some(leader)) = now.map(|e| e.leader)
                    && self
                        .send(&leader.id, &format!("[capi] {head}\n{steps}"))
                        .await
                {
                    self.expect_handled(&leader.id, 1);
                    return Some(leader.id);
                }
                tracing::warn!(task = id, error = %err, "no leader for a plan check's findings");
                None
            }
        }
    }

    async fn try_start_leader(
        &self,
        root: &TaskNode,
        head: &str,
        steps: &str,
    ) -> Result<String, CaptainError> {
        let id = &root.task.id;
        let draft = root.task.phase == TaskPhase::Draft;
        let brief = self.store.query(|c| c.task_brief(id))?.brief;
        let submit = if draft {
            " Then write the plan's parts if it has none, and submit it as above."
        } else {
            ""
        };
        let brief = format!(
            "{}\n\n## Start here: the split is there already\n\nThe person split this task by hand and had it checked. Keep their split: change only what a finding needs, and do not start over or add options.{submit}\n\n{head}\n{steps}",
            sized_brief(&self.rt, &self.store, &brief, id, draft)
        );
        let (model, effort) =
            model_and_effort(&self.rt, &self.store, &root.task, RunRole::Leader).await?;
        let model = model.unwrap_or_else(|| self.rt.config.default_model.clone());
        let mut req = StartRunRequest::new(id, RunRole::Leader, brief, model);
        req.effort = effort;
        // The submit after its fixes needs no second check (#194).
        let sent_back = self.reviews.sent_backs(id);
        let run = self.rt.run_control().start_run(req, "system").await?;
        self.lock().checked_on_submit.insert(id.clone(), sent_back);
        self.expect_handled(&run.id, 1);
        let p = SetLeaderParams {
            id: id.clone(),
            run_id: run.id.clone(),
        };
        if let Err(err) = self
            .store
            .command_as("system", |c, ctx| c.task_set_leader(ctx, &p))
        {
            tracing::warn!(task = id, error = %err, "could not record the leader of a checked plan");
        }
        self.note(id, "a leader was started to deal with the plan check");
        Ok(run.id)
    }

    fn expect_handled(&self, run: &str, open: usize) {
        if open > 0 {
            self.lock().handling.insert(run.to_owned(), false);
        }
    }

    /// A leader that was given findings ended a turn. What it left open nobody sees, so it hears
    /// that once.
    pub(super) fn on_leader_turn(self: &Arc<Self>, run: &Run) {
        {
            let mut st = self.lock();
            let Some(working) = st.handling.get_mut(&run.id) else {
                return;
            };
            if run.state == RunState::Working {
                *working = true;
                return;
            }
            // Idle before it took up the message: that was the end of an earlier turn.
            let over = run.state.is_terminal() || (run.state == RunState::Idle && *working);
            if !over {
                return;
            }
            st.handling.remove(&run.id);
        }
        let Some(root) = run.task_id.clone().filter(|_| run.state == RunState::Idle) else {
            return;
        };
        let open = self.store.query(|c| waiting(c, &root)).unwrap_or_default();
        if open == 0 {
            return;
        }
        let (me, run) = (Arc::clone(self), run.id.clone());
        tokio::spawn(async move {
            let message = format!(
                "[capi] {open} plan check finding(s) are still open under {root}. The person does not see them, so an open one is lost. {} Resolve each one: fixed, or with your reason why not; what only the person can decide goes to them as a card (`capi ask create … --route-to user`). If you are waiting for something before you can, reply \"ok\".",
                findings_hint(&root)
            );
            me.send(&run, &message).await;
        });
    }

    fn captain_draft(&self, task_id: &str) -> bool {
        self.reviews.captain_draft(task_id).unwrap_or_else(|err| {
            tracing::warn!(task = task_id, error = %err, "could not tell who drafted a checked plan");
            false
        })
    }
}

/// A finished tree has no leader any more, and a paused one gets none until it goes on.
fn may_be_led(root: &TaskNode) -> bool {
    !matches!(
        root.task.intent,
        TaskIntent::Done | TaskIntent::Cancelled | TaskIntent::Blocked
    )
}

fn how_it_ended(c: &Core, task_id: &str) -> Result<Ended, CaptainError> {
    let nodes = c.task_nodes()?;
    let node = nodes.get(task_id);
    let root = node
        .and_then(|n| top_of(&nodes, n))
        .and_then(|id| nodes.get(&id).cloned());
    let leaders: Vec<Run> = c
        .runs_active()?
        .into_iter()
        .map(|r| r.run)
        .filter(|r| r.role == RunRole::Leader && r.state.is_live())
        .collect();
    // The nearest one above, as for questions (`Asks::leader_for`).
    let mut at = node;
    let mut leader = None;
    for _ in 0..nodes.len() {
        let Some(n) = at else { break };
        leader = leaders
            .iter()
            .find(|r| r.task_id.as_deref() == Some(n.task.id.as_str()))
            .cloned();
        if leader.is_some() {
            break;
        }
        at = n.task.parent_id.as_ref().and_then(|p| nodes.get(p));
    }
    Ok(Ended {
        title: node.map(|n| n.task.title.clone()).unwrap_or_default(),
        root,
        leader,
        open: waiting(c, task_id)?,
    })
}

/// How many findings nobody has dealt with. A reshape suggestion is only recorded (shadow mode).
fn waiting(c: &Core, task_id: &str) -> Result<usize, CaptainError> {
    let open = open_findings(c, task_id)?;
    let suggestion = format!("{RESHAPE_LABEL}:");
    let mine = open.iter().filter(|f| !f.kind.starts_with(&suggestion));
    Ok(mine.count())
}

#[cfg(test)]
#[path = "deliver_tests.rs"]
mod tests;
