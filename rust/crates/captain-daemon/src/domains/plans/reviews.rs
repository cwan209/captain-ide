//! Needs-you `plan_review` items (§5.4) for draft trees: Captain's drafts (a complex top-level
//! task, or its split of an approved one, #120) wait for the user's plan.approve on the root, so
//! they must show up where the user looks, not only in chat.
//!
//! A review is filed when Captain says the plan is ready (`plan.submit`), not when the tree goes
//! quiet: a timer filed reviews of half-built trees mid-edit (Mac mini 12/17), which y could then
//! approve (Luke 12/17: Captain says it is done, then the review opens). As a net for a Captain
//! that forgets, the end of each Captain turn files reviews for trees changed since their last
//! review closed. Approving its drafts, cancelling or archiving the root closes its review.
//! That net first reminds Captain to write the prose and submit, and files only the next time
//! its turn ends without a change: filed straight away, the review reached the person with no
//! prose and no plan check, and the planning stage looked skipped (Luke 12/20). A planner that
//! changes the tree in every turn and never submits gets [`MOST_REMINDERS`]: each one is a turn of
//! its own, and it went on for good (exploratory test 12/23).
//! A planner with an open question to the person is waiting, not forgetting: the net holds until
//! it is answered, else the approval card stood beside the question over an empty plan (Mac mini
//! 12/22).
//! Answering a review instead of approving it is "send back": the note goes to Captain, the tree
//! stays a draft until it submits again.

mod briefs;
mod drafts;
mod gaps;
mod pages;
mod sent_back;

use drafts::{DraftTree, asked_trees, draft_roots, drafted_by_person, lacks_prose, reviews_of};
use gaps::Gaps;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, PoisonError};

use captain_core::domains::asks::{AnswerParams, DismissParams};
use captain_core::{
    Ask, AskKind, AskListParams, AskState, CreateAskParams, RunRole, RunState, TaskIntent,
    TaskNode, TaskPhase,
};
use captain_protocol::{CaptainError, ErrorCode};
use serde::Deserialize;
use serde_json::Value;

use super::comments::CommentRouting;
use super::{PLAN_REVIEW_SEND_BACK, is_live_node, planner, top_of};
use captain_adapters::Origin;

use crate::bus::Subscription;
use crate::domain::{BoxFuture, Call, Domain, Registry};
use crate::domains::verify::in_flight::InFlightFile;
use crate::events::Committed;
use crate::run_control::{RunChanged, short_id};
use crate::runtime::Runtime;
use crate::store::Store;

/// Answer written on a review closed because its plan was approved (by anyone, any client).
pub const APPROVED: &str = "approved";

/// Separates the fixed text from the submitter's note, which the TUI shows on the card.
pub const NOTE_MARK: &str = "\n---\n";

/// Reminders in a row about one tree, before its review is filed as it is.
const MOST_REMINDERS: u32 = 3;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SubmitParams {
    pub id: String,
    pub note: Option<String>,
}

/// The net filed a tree's review for a planner that never submitted: its plan is checked like a
/// submitted one. Without this the person got it unchecked (real Claude, 12/24).
#[derive(Debug, Clone)]
pub struct FiledUnsubmitted {
    pub root_id: String,
    /// The planner, as the actor of a call.
    pub planner: String,
}

#[derive(Debug)]
pub struct PlanReviews {
    rt: Arc<Runtime>,
    store: Arc<Store>,
    comments: Arc<CommentRouting>,
    subs: Mutex<Vec<Subscription>>,
    /// Draft trees Captain was reminded to submit, with the tree's change time then and how often.
    reminded: Mutex<HashMap<String, (String, u32)>>,
    /// Times the person sent each tree's plan back: a resubmit after one is checked again.
    sent_back: Mutex<HashMap<String, u32>>,
    /// Times each tree's leader was told what its plan lacks.
    told_gaps: Mutex<HashMap<String, gaps::Told>>,
    /// Answers whose planner may not have them yet: the person's words, on no other card.
    untold: InFlightFile<()>,
}

/// What a committed batch asks of the reviews, picked under the store lock.
#[derive(Debug, Default)]
struct Work {
    task_changed: bool,
    answered: Vec<String>,
    /// Tasks whose phase went draft → approved, and who approved the first one.
    approved: Vec<String>,
    approver: Option<String>,
    by_person: bool,
}

impl PlanReviews {
    #[must_use]
    pub fn new(rt: Arc<Runtime>, store: Arc<Store>, comments: Arc<CommentRouting>) -> Arc<Self> {
        let untold = InFlightFile::named(&rt.config.home, "sent-back-untold.json");
        untold.load();
        Arc::new(Self {
            rt,
            store,
            comments,
            untold,
            subs: Mutex::new(Vec::new()),
            reminded: Mutex::new(HashMap::new()),
            sent_back: Mutex::new(HashMap::new()),
            told_gaps: Mutex::new(HashMap::new()),
        })
    }

    /// `plan.submit`: the tree holding `id` is ready; its open review (filed now if none).
    pub fn submit(&self, call: &Call, p: &SubmitParams) -> Result<Ask, CaptainError> {
        let (tree, open, by_person, gaps) = self.store.query(|c| {
            let task = c.task_get(&p.id)?.task;
            let nodes = c.task_nodes()?;
            let top = nodes.get(&task.task.id).and_then(|n| top_of(&nodes, n));
            let tree = top.and_then(|t| draft_roots(c).ok()?.remove(&t));
            let Some(tree) = tree else {
                return Err(CaptainError::new(
                    ErrorCode::Validation,
                    format!(
                        "no draft plan to review under {}: its tree has no live draft task, or a leader runs it",
                        short_id(&task.task.id)
                    ),
                )
                .with_hint("create the subtasks without --phase (drafts), then submit the top-level task"));
            };
            let open = reviews_of(c, &tree.root.task.id)?
                .into_iter()
                .find(|a| a.state == AskState::Open);
            let by_person = drafted_by_person(c, &tree.root.task.id)?;
            if call.caller.actor != "user" && !by_person && lacks_prose(c, &tree.root.task.id)? {
                let id = short_id(&tree.root.task.id);
                return Err(CaptainError::new(
                    ErrorCode::Validation,
                    format!("the plan {id} has subtasks but no prose: write it before you submit"),
                )
                .with_hint(format!(
                    "capi plan write {id} --parts-file <JSON file> --expect-version <v from capi plan show {id} --json, 0 at first> (goal, decisions, risks), then submit again"
                )));
            }
            let root = &tree.root.task.id;
            // The person may hand in what they like, and Captain has not read the leader's guide.
            let by_leader = call.caller.actor != "user" && planner(c, root)?.is_some();
            let gaps = if by_leader {
                gaps::find(c, root)?
            } else {
                Gaps::default()
            };
            Ok((tree, open, by_person, gaps))
        })?;
        self.refuse_gaps(&tree.root.task.id, &gaps, p.note.as_deref())?;
        let note = gaps::noted(p.note.as_deref(), &gaps);
        let body = review_body(&tree.root, note.as_deref(), by_person);
        if let Some(open) = open {
            if open.text() == body || p.note.is_none() {
                return Ok(open);
            }
            // A resubmission with a new note replaces the open review, so the card shows what
            // changed (Mac mini 12/17: the old note stayed up after Captain revised and submitted
            // again).
            let dp = DismissParams {
                id: open.id,
                reason: Some("replaced by a newer submission".into()),
            };
            // The caller's idempotency key names the review this call files: two commands under
            // one key made the second refuse as "a different call" after the first had committed.
            // A retry needs no key here: the open review it finds then is the one filed below,
            // and it returns that before reaching this.
            let mut dismiss = call.clone();
            dismiss.opts.idempotency_key = None;
            self.store
                .command(&dismiss, |c, ctx| c.ask_dismiss(ctx, &dp))?;
        }
        let cp = CreateAskParams {
            body,
            task_id: Some(tree.root.task.id.clone()),
            kind: Some(AskKind::PlanReview),
            route_to: Some("user".into()),
            ..CreateAskParams::default()
        };
        Ok(self
            .store
            .command(call, |c, ctx| c.ask_create(ctx, &cp))?
            .ask)
    }

    /// `task_id` is in a draft tree waiting for the person's approval that Captain drafted:
    /// findings on it are Captain's to act on, not the person's own split (#172 follow-up).
    pub fn captain_draft(&self, task_id: &str) -> Result<bool, CaptainError> {
        self.store.query(|c| {
            let nodes = c.task_nodes()?;
            let Some(top) = nodes.get(task_id).and_then(|n| top_of(&nodes, n)) else {
                return Ok(false);
            };
            if !draft_roots(c)?.contains_key(&top) {
                return Ok(false);
            }
            Ok(!drafted_by_person(c, &top)?)
        })
    }

    /// The end of a planner's turn (Captain's, or with `leader` the run writing a draft tree's
    /// plan): a changed, unsubmitted draft of its own gets a reminder the first time and its
    /// review the next. Returns the reminders to send.
    fn file_missing(&self, leader: Option<&str>) -> Result<Vec<String>, CaptainError> {
        let (due, rested): (Vec<(DraftTree, Gaps)>, Vec<String>) = self.store.query(|c| {
            let mut due = Vec::new();
            let mut rested = Vec::new();
            let asked = asked_trees(c)?;
            for tree in draft_roots(c)?.into_values() {
                if planner(c, &tree.root.task.id)?.as_deref() != leader {
                    continue;
                }
                // The net is for Captain's plans; a person's own draft is reviewed when they
                // submit it.
                if drafted_by_person(c, &tree.root.task.id)? {
                    continue;
                }
                let reviews = reviews_of(c, &tree.root.task.id)?;
                if reviews.iter().any(|a| a.state == AskState::Open) {
                    rested.push(tree.root.task.id);
                    continue;
                }
                let closed = |a: &Ask| {
                    a.answered_at
                        .clone()
                        .unwrap_or_else(|| a.created_at.clone())
                };
                let settled = reviews.iter().max_by_key(|a| closed(a)).is_some_and(|a| {
                    closed(a) > tree.changed_at && !(leader.is_some() && was_sent_back(a))
                });
                if settled {
                    rested.push(tree.root.task.id);
                    continue;
                }
                // Paused by 标为卡住: the pause stopped its planner mid-plan, nothing to approve yet.
                let paused = tree.root.task.intent == TaskIntent::Blocked;
                if paused || asked.contains(&tree.root.task.id) {
                    rested.push(tree.root.task.id);
                    continue;
                }
                let gaps = match leader {
                    Some(_) => gaps::find(c, &tree.root.task.id)?,
                    None => Gaps::default(),
                };
                due.push((tree, gaps));
            }
            Ok((due, rested))
        })?;
        let mut reminders = Vec::new();
        let mut files = Vec::new();
        {
            let mut reminded = self.reminded.lock().unwrap_or_else(PoisonError::into_inner);
            // Once answered or sent back, the plan gets its own reminders before the net files it.
            for id in &rested {
                reminded.remove(id);
            }
            for (tree, gaps) in due {
                let times = match reminded.remove(&tree.root.task.id) {
                    Some((at, _)) if at == tree.changed_at => MOST_REMINDERS,
                    Some((_, n)) => n,
                    None => 0,
                };
                if times >= MOST_REMINDERS {
                    files.push((tree.root, gaps));
                } else {
                    reminders.push(reminder(&tree.root, &gaps.all()));
                    let now = (tree.changed_at, times.saturating_add(1));
                    reminded.insert(tree.root.task.id.clone(), now);
                }
            }
        }
        for (root, gaps) in files {
            let note = gaps::noted(None, &gaps);
            let cp = CreateAskParams {
                body: review_body(&root, note.as_deref(), false),
                task_id: Some(root.task.id.clone()),
                kind: Some(AskKind::PlanReview),
                route_to: Some("user".into()),
                ..CreateAskParams::default()
            };
            self.store
                .command_as("system", |c, ctx| c.ask_create(ctx, &cp))?;
            self.rt.bus.emit(&FiledUnsubmitted {
                root_id: root.task.id,
                planner: leader.map_or_else(|| "captain".to_owned(), |run| format!("run:{run}")),
            });
        }
        Ok(reminders)
    }

    /// Reviews whose plan is no longer a live draft: approved → answered, otherwise dismissed.
    async fn close_stale(&self) -> Result<(), CaptainError> {
        let stale: Vec<(Ask, Option<TaskNode>)> = self.store.query(|c| {
            let open: Vec<Ask> = c
                .ask_all(&AskListParams {
                    state: Some(AskState::Open),
                    ..AskListParams::default()
                })?
                .into_iter()
                .filter(|a| a.kind == AskKind::PlanReview)
                .collect();
            if open.is_empty() {
                return Ok(Vec::new());
            }
            let drafts = draft_roots(c)?;
            let nodes = c.task_nodes()?;
            Ok(open
                .into_iter()
                .filter(|a| a.task_id.as_ref().is_none_or(|t| !drafts.contains_key(t)))
                .map(|a| {
                    let task = a.task_id.as_ref().and_then(|t| nodes.get(t).cloned());
                    (a, task)
                })
                .collect())
        })?;
        for (ask, task) in stale {
            let approved = task
                .as_ref()
                .filter(|t| t.task.phase == TaskPhase::Approved && is_live_node(t));
            if let Some(task) = approved {
                let ap = AnswerParams {
                    id: ask.id.clone(),
                    text: APPROVED.into(),
                };
                self.store
                    .command_as("system", |c, ctx| c.ask_answer(ctx, &ap))?;
                // Without this Captain learns of the approval only by asking (Mac mini 12/17).
                let mut text = format!(
                    "The plan \"{}\" ({}) was approved. The scheduler and its leader start the work; do not start runs in it yourself. You hear from it again when the whole tree is done or blocked, a run fails, or a question is routed to you. No reply needed.",
                    task.task.title,
                    short_id(&task.task.id)
                );
                let comments = self.comments.hand_over(&task.task.id);
                text.push_str(&comments);
                self.comments.no_more_waiting(&task.task.id).await;
                let rc = self.rt.run_control();
                let told = if comments.is_empty() {
                    rc.mention_to_captain(&text).await
                } else {
                    rc.notify_captain(&text).await
                };
                if let Err(err) = told {
                    tracing::warn!(error = %err, "could not tell Quoll a plan was approved");
                }
            } else {
                let dp = DismissParams {
                    id: ask.id.clone(),
                    reason: Some("the plan is no longer a draft".into()),
                };
                self.store
                    .command_as("system", |c, ctx| c.ask_dismiss(ctx, &dp))?;
            }
        }
        Ok(())
    }

    /// A leader asks the person to approve drafts below its task with a plain question (it cannot
    /// approve them itself): once the person approves them, that question is answered, or it sat
    /// in Needs you after the fact (Mac mini 12/17). Matched by wording, on the approved draft or
    /// a task above it, so its other questions stay open.
    fn close_approval_questions(&self, w: &Work) -> Result<(), CaptainError> {
        if w.approved.is_empty() {
            return Ok(());
        }
        // Say who approved: a leader approving its own new subtask is not the person (Mac mini
        // 12/17).
        let by = if w.by_person {
            "the person approved this plan".to_owned()
        } else {
            let who = w.approver.as_deref().unwrap_or("someone");
            let who = who
                .strip_prefix("run:")
                .map_or_else(|| who.to_owned(), |r| format!("run {}", short_id(r)));
            format!("approved by {who}, not by the person")
        };
        let open: Vec<Ask> = self.store.query(|c| {
            let nodes = c.task_nodes()?;
            let mut near = HashSet::new();
            for id in &w.approved {
                let mut n = nodes.get(id);
                while let Some(node) = n {
                    if !near.insert(node.task.id.clone()) {
                        break;
                    }
                    n = node.task.parent_id.as_ref().and_then(|p| nodes.get(p));
                }
            }
            Ok(c.ask_all(&AskListParams {
                state: Some(AskState::Open),
                ..AskListParams::default()
            })?
            .into_iter()
            .filter(|a| {
                a.kind == AskKind::Question
                    && a.author.starts_with("run:")
                    && a.task_id.as_ref().is_some_and(|t| near.contains(t))
                    && asks_for_approval(&a.body)
            })
            .collect())
        })?;
        for ask in open {
            let ap = AnswerParams {
                id: ask.id,
                text: format!("Approved: {by}."),
            };
            self.store
                .command_as("system", |c, ctx| c.ask_answer(ctx, &ap))?;
        }
        Ok(())
    }

    /// Bus listener, under the store lock: only reads the batch.
    fn pick(batch: &Committed) -> Work {
        let mut w = Work::default();
        for e in batch.0.iter() {
            let j = &e.json;
            let kind = j.get("type").and_then(Value::as_str).unwrap_or_default();
            if e.entity == "task" {
                w.task_changed = true;
            }
            if kind == "ask.answered" {
                w.answered.push(e.entity_id.clone());
            }
            let phase = |side: &str| {
                j.get("payload")
                    .and_then(|p| p.get(side))
                    .and_then(|s| s.get("phase"))
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            };
            if kind == "task.updated"
                && phase("before").as_deref() == Some("draft")
                && phase("after").as_deref() == Some("approved")
            {
                let actor = j
                    .get("actor")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                if actor == "user" {
                    w.by_person = true;
                }
                if w.approver.is_none() {
                    w.approver = Some(actor);
                }
                w.approved.push(e.entity_id.clone());
            }
        }
        w
    }

    async fn on_batch(self: Arc<Self>, w: Work) {
        for id in &w.approved {
            self.forget_gaps(id);
        }
        self.forward_all(&w.answered).await;
        if w.task_changed
            && let Err(err) = self.close_stale().await
        {
            tracing::warn!(error = %err, "could not close plan reviews");
        }
        if let Err(err) = self.close_approval_questions(&w) {
            tracing::warn!(error = %err, "could not close approval questions");
        }
    }
}

/// The person answered it with what to change. A leader that then ends its turn with nothing
/// changed and nothing submitted left them waiting for good (exploratory test 12/23). What Captain
/// says instead of submitting stands in its chat.
fn was_sent_back(review: &Ask) -> bool {
    review.state == AskState::Answered && review.answer.as_deref() != Some(APPROVED)
}

fn reminder(root: &TaskNode, gaps: &[String]) -> String {
    let id = short_id(&root.task.id);
    let mut text = format!(
        "[plan not submitted] Your draft plan \"{}\" ({id}) changed or was sent back, but you did not submit it: the person has not been asked to review it and no plan check ran. If the tree is complete, write its prose unless it has some (`capi plan write {id} --parts-file <JSON file> --expect-version <v from capi plan show {id} --json, 0 at first>`: goal, decisions, risks), then run `capi plan submit {id} --note \"<what to look at>\"` and act on the plan check as usual. If you are still building it or waiting for the person, reply \"ok\": it goes to their Needs you as it is when your next turn ends.",
        root.task.title
    );
    if !gaps.is_empty() {
        text.push_str(" The plan still lacks: ");
        text.push_str(&gaps.join("; "));
        text.push('.');
    }
    text
}

/// `/approv|批准/i`.
fn asks_for_approval(body: &str) -> bool {
    body.to_lowercase().contains("approv") || body.contains("批准")
}

fn review_body(root: &TaskNode, note: Option<&str>, by_person: bool) -> String {
    let id = short_id(&root.task.id);
    let n = note.map(str::trim).unwrap_or_default();
    let approve = format!(
        "Approve: capi plan approve {id} --expect-version <the top-level task's version, from capi task get {id}>."
    );
    let second = if by_person {
        format!("{approve} Comment on it in the plan page.")
    } else {
        format!(
            "{approve} {PLAN_REVIEW_SEND_BACK} with a note: capi ask answer <this ask> --text \"...\"."
        )
    };
    let body = format!(
        "Plan draft \"{}\" waits for your review.\n{second}",
        root.task.title
    );
    if n.is_empty() {
        body
    } else {
        format!("{body}{NOTE_MARK}{n}")
    }
}

impl Domain for PlanReviews {
    fn name(&self) -> &'static str {
        "plan-reviews"
    }

    /// plan.submit is registered by the plan check domain, which checks a submitted plan.
    fn register(self: Arc<Self>, _reg: &mut Registry) -> Result<(), CaptainError> {
        Ok(())
    }

    fn start(self: Arc<Self>) -> BoxFuture<'static, Result<(), CaptainError>> {
        let me = Arc::clone(&self);
        let on_commit = self.rt.bus.on(move |b: &Committed| {
            let w = Self::pick(b);
            me.keep_untold(&w.answered);
            if w.task_changed || !w.answered.is_empty() || !w.approved.is_empty() {
                tokio::spawn(Arc::clone(&me).on_batch(w));
            }
        });
        let me = Arc::clone(&self);
        let on_run = self.rt.bus.on(move |RunChanged(run): &RunChanged| {
            let leader = match run.role {
                RunRole::Captain => None,
                RunRole::Leader if run.task_id.is_some() => Some(run.id.clone()),
                _ => return,
            };
            if run.state != RunState::Idle {
                return;
            }
            let me = Arc::clone(&me);
            tokio::spawn(async move {
                let reminders = me.file_missing(leader.as_deref()).unwrap_or_else(|err| {
                    tracing::warn!(error = %err, "could not file plan reviews");
                    Vec::new()
                });
                let rc = me.rt.run_control();
                for text in reminders {
                    let sent = match &leader {
                        Some(run) => rc.send_to_run(run, &text, Origin::System).await.map(|_| ()),
                        None => rc.notify_captain(&text).await,
                    };
                    if let Err(err) = sent {
                        tracing::warn!(error = %err, "could not remind a planner to submit a plan");
                    }
                }
            });
        });
        self.subs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .extend([on_commit, on_run]);
        Box::pin(async move {
            if let Err(err) = self.close_stale().await {
                tracing::warn!(error = %err, "could not close plan reviews");
            }
            self.forward_untold();
            Ok(())
        })
    }

    fn stop(self: Arc<Self>) -> BoxFuture<'static, ()> {
        self.subs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        Box::pin(async {})
    }
}

#[cfg(test)]
#[path = "reviews_tests.rs"]
mod tests;
