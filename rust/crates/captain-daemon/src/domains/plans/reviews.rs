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
//! prose and no plan check, and the planning stage looked skipped (Luke 12/20).
//! Answering a review instead of approving it is "send back": the note goes to Captain, the tree
//! stays a draft until it submits again.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, PoisonError};

use captain_core::domains::asks::{AnswerParams, DismissParams};
use captain_core::domains::tasks::{HistoryParams, TaskTreeParams};
use captain_core::{
    Ask, AskKind, AskListParams, AskState, CommentListParams, CommentThreadState, Core,
    CreateAskParams, RunRole, RunState, TaskNode, TaskPhase,
};
use captain_protocol::{CaptainError, ErrorCode};
use serde::Deserialize;
use serde_json::Value;

use super::comments::CommentRouting;
use super::{PLAN_REVIEW_SEND_BACK, is_live_node, top_of};
use crate::bus::Subscription;
use crate::domain::{BoxFuture, Call, Domain, Registry};
use crate::domains::text::utf16_prefix;
use crate::events::Committed;
use crate::run_control::{RunChanged, short_id};
use crate::runtime::Runtime;
use crate::store::Store;

/// Answer written on a review closed because its plan was approved (by anyone, any client).
pub const APPROVED: &str = "approved";

/// Separates the fixed text from the submitter's note, which the TUI shows on the card.
pub const NOTE_MARK: &str = "\n---\n";

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SubmitParams {
    pub id: String,
    pub note: Option<String>,
}

/// A draft tree waiting for the person's approval, with the latest change anywhere in it.
#[derive(Debug, Clone)]
struct DraftTree {
    root: TaskNode,
    changed_at: String,
}

#[derive(Debug)]
pub struct PlanReviews {
    rt: Arc<Runtime>,
    store: Arc<Store>,
    comments: Arc<CommentRouting>,
    subs: Mutex<Vec<Subscription>>,
    /// Draft trees Captain was reminded to submit, with the tree's change time then.
    reminded: Mutex<HashMap<String, String>>,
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
        Arc::new(Self {
            rt,
            store,
            comments,
            subs: Mutex::new(Vec::new()),
            reminded: Mutex::new(HashMap::new()),
        })
    }

    /// `plan.submit`: the tree holding `id` is ready; its open review (filed now if none).
    pub fn submit(&self, call: &Call, p: &SubmitParams) -> Result<Ask, CaptainError> {
        let (tree, open, by_person) = self.store.query(|c| {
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
            if call.caller.actor == "captain" && !by_person && lacks_prose(c, &tree.root.task.id)? {
                let id = short_id(&tree.root.task.id);
                return Err(CaptainError::new(
                    ErrorCode::Validation,
                    format!("the plan {id} has subtasks but no prose: write it before you submit"),
                )
                .with_hint(format!(
                    "capi plan prose {id} --prose-file <file> --expect-version <v from capi plan show {id} --json> (goal, approach, trade-offs, risks), then submit again"
                )));
            }
            Ok((tree, open, by_person))
        })?;
        let body = review_body(&tree.root, p.note.as_deref(), by_person);
        if let Some(open) = open {
            if open.body == body || p.note.is_none() {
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

    /// The end of a Captain turn: a changed, unsubmitted Captain draft gets a reminder the first
    /// time and its review the next. Returns the reminders to send.
    fn file_missing(&self) -> Result<Vec<String>, CaptainError> {
        let due: Vec<DraftTree> = self.store.query(|c| {
            let mut due = Vec::new();
            for tree in draft_roots(c)?.into_values() {
                // The net is for Captain's plans; a person's own draft is reviewed when they
                // submit it.
                if drafted_by_person(c, &tree.root.task.id)? {
                    continue;
                }
                let reviews = reviews_of(c, &tree.root.task.id)?;
                if reviews.iter().any(|a| a.state == AskState::Open) {
                    continue;
                }
                let last_closed = reviews
                    .iter()
                    .map(|a| a.answered_at.as_ref().unwrap_or(&a.created_at))
                    .max();
                if last_closed.is_some_and(|t| *t > tree.changed_at) {
                    continue;
                }
                due.push(tree);
            }
            Ok(due)
        })?;
        let mut reminders = Vec::new();
        let mut files = Vec::new();
        {
            let mut reminded = self.reminded.lock().unwrap_or_else(PoisonError::into_inner);
            for tree in due {
                if reminded.get(&tree.root.task.id) == Some(&tree.changed_at) {
                    reminded.remove(&tree.root.task.id);
                    files.push(tree.root);
                } else {
                    reminders.push(reminder(&tree.root));
                    reminded.insert(tree.root.task.id.clone(), tree.changed_at);
                }
            }
        }
        for root in files {
            let cp = CreateAskParams {
                body: review_body(&root, None, false),
                task_id: Some(root.task.id.clone()),
                kind: Some(AskKind::PlanReview),
                route_to: Some("user".into()),
                ..CreateAskParams::default()
            };
            self.store
                .command_as("system", |c, ctx| c.ask_create(ctx, &cp))?;
        }
        Ok(reminders)
    }

    /// Reviews whose plan is no longer a live draft: approved → answered, otherwise dismissed.
    async fn close_stale(&self) -> Result<(), CaptainError> {
        let stale: Vec<(Ask, Option<TaskNode>)> = self.store.query(|c| {
            let open: Vec<Ask> = c
                .ask_list(&AskListParams {
                    state: Some(AskState::Open),
                    limit: Some(500),
                    ..AskListParams::default()
                })?
                .items
                .into_iter()
                .filter(|a| a.kind == AskKind::PlanReview)
                .collect();
            if open.is_empty() {
                return Ok(Vec::new());
            }
            let drafts = draft_roots(c)?;
            let mut nodes = c.task_nodes()?;
            Ok(open
                .into_iter()
                .filter(|a| a.task_id.as_ref().is_none_or(|t| !drafts.contains_key(t)))
                .map(|a| {
                    let task = a.task_id.as_ref().and_then(|t| nodes.remove(t));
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
                text.push_str(&self.comments.hand_over(&task.task.id));
                if let Err(err) = self.rt.run_control().notify_captain(&text).await {
                    tracing::warn!(error = %err, "could not tell Captain a plan was approved");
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
            Ok(c.ask_list(&AskListParams {
                state: Some(AskState::Open),
                limit: Some(500),
                ..AskListParams::default()
            })?
            .items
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

    /// The tree's open comment threads, so a sent-back plan carries everything the user left on it.
    fn open_comments(core: &Core, root_id: &str) -> Result<Vec<String>, CaptainError> {
        let open = core.comment_list(&CommentListParams {
            root_id: Some(root_id.to_owned()),
            state: Some(CommentThreadState::Open),
            ..CommentListParams::default()
        })?;
        if open.is_empty() {
            return Ok(Vec::new());
        }
        let mut out = vec![
            String::new(),
            format!(
                "Open comments on the plan ({}; capi comment list --root-id {} --state open):",
                open.len(),
                short_id(root_id)
            ),
        ];
        for t in open.iter().take(10) {
            let first = t
                .comments
                .first()
                .map(|c| c.body.replace('\n', " "))
                .unwrap_or_default();
            let on = if t.field == captain_core::CommentField::Node {
                String::new()
            } else {
                format!(
                    " on {} \"{}\"",
                    t.field.as_str(),
                    utf16_prefix(&t.quote, 60)
                )
            };
            out.push(format!(
                "- {}{on}: {}",
                short_id(&t.id),
                utf16_prefix(&first, 200)
            ));
        }
        if open.len() > 10 {
            out.push(format!("- … {} more", open.len() - 10));
        }
        out.push("Answer and resolve each as you revise (capi comment reply / resolve).".into());
        Ok(out)
    }

    /// An answered review whose tree is still a draft was sent back: Captain gets the note.
    async fn forward_sent_back(&self, ask_id: &str) -> Result<(), CaptainError> {
        let text = self.store.query(|c| {
            let Ok(got) = c.ask_get(ask_id) else {
                return Ok(None);
            };
            let ask = got.ask;
            let (AskKind::PlanReview, Some(task_id), Some(answer)) =
                (ask.kind, &ask.task_id, &ask.answer)
            else {
                return Ok(None);
            };
            let Some(root) = c.task_nodes()?.remove(task_id) else {
                return Ok(None);
            };
            if !draft_roots(c)?.contains_key(&root.task.id)
                || drafted_by_person(c, &root.task.id)?
            {
                return Ok(None);
            }
            let mut text = vec![
                format!(
                    "[plan sent back] The user did not approve the plan \"{}\" ({}). Their note:",
                    root.task.title,
                    short_id(&root.task.id)
                ),
                answer.clone(),
            ];
            text.extend(Self::open_comments(c, &root.task.id)?);
            text.push(String::new());
            text.push(format!(
                "Revise the draft tree (capi task set / task new / task move / task block); it stays a draft. \
                 When it is ready, run `capi plan submit {} --note \"<what you changed>\"` \
                 to put it back in their Needs you. Do not approve it yourself.",
                short_id(&root.task.id)
            ));
            Ok(Some((root.task.id, text.join("\n"))))
        })?;
        let Some((root_id, text)) = text else {
            return Ok(());
        };
        self.comments.discard_for(&root_id);
        if let Err(err) = self.rt.run_control().relay_to_captain(&text).await {
            tracing::warn!(ask = ask_id, error = %err, "could not tell Captain about a sent-back plan");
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
        for id in &w.answered {
            if let Err(err) = self.forward_sent_back(id).await {
                tracing::warn!(error = %err, "could not forward a sent-back plan");
            }
        }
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

/// Every plan review of a task, newest first.
fn reviews_of(c: &Core, task_id: &str) -> Result<Vec<Ask>, CaptainError> {
    Ok(c.ask_list(&AskListParams {
        task_id: Some(task_id.to_owned()),
        limit: Some(200),
        ..AskListParams::default()
    })?
    .items
    .into_iter()
    .filter(|a| a.kind == AskKind::PlanReview)
    .collect())
}

/// Trees waiting for the user's plan approval: live top-level trees holding a live draft node (a
/// draft root, or Captain's draft split of an approved task), unless a live leader runs the tree:
/// drafts under it are the leader's to approve.
fn draft_roots(c: &Core) -> Result<HashMap<String, DraftTree>, CaptainError> {
    let nodes = c.task_nodes()?;
    let led: HashSet<String> = c
        .runs_active()?
        .into_iter()
        .filter(|r| r.run.role == RunRole::Leader && r.run.state.is_live())
        .filter_map(|r| r.run.task_id)
        .collect();
    let mut out: HashMap<String, DraftTree> = HashMap::new();
    let mut changed: HashMap<String, String> = HashMap::new();
    for n in nodes.values() {
        let Some(top) = top_of(&nodes, n) else {
            continue;
        };
        let latest = changed.entry(top.clone()).or_default();
        if n.task.updated_at > *latest {
            latest.clone_from(&n.task.updated_at);
        }
        let Some(root) = nodes.get(&top) else {
            continue;
        };
        if !is_live_node(root) || led.contains(&root.task.id) || out.contains_key(&top) {
            continue;
        }
        if n.task.phase == TaskPhase::Draft && is_live_node(n) {
            out.insert(
                top,
                DraftTree {
                    root: root.clone(),
                    changed_at: String::new(),
                },
            );
        }
    }
    for (id, tree) in &mut out {
        tree.changed_at = changed
            .get(id)
            .cloned()
            .unwrap_or_else(|| tree.root.task.updated_at.clone());
    }
    Ok(out)
}

/// Every live draft node in the tree was created by the person (TUI or `capi` as the user), so
/// Captain has no part in it: nothing to send back to it (Mac mini 12/17).
fn drafted_by_person(c: &Core, root_id: &str) -> Result<bool, CaptainError> {
    let tree = c.task_tree(&TaskTreeParams {
        root_id: Some(root_id.to_owned()),
        ..TaskTreeParams::default()
    })?;
    let drafts: Vec<&TaskNode> = tree
        .nodes
        .iter()
        .filter(|n| n.task.phase == TaskPhase::Draft && is_live_node(n))
        .collect();
    if drafts.is_empty() {
        return Ok(false);
    }
    for n in drafts {
        let history = c.task_history(&HistoryParams {
            id: n.task.id.clone(),
            limit: Some(500),
            cursor: None,
        })?;
        if !history
            .items
            .iter()
            .any(|i| i.kind == "task.created" && i.actor == "user")
        {
            return Ok(false);
        }
    }
    Ok(true)
}

/// A tree with subtasks whose top-level task has no prose yet.
fn lacks_prose(c: &Core, root_id: &str) -> Result<bool, CaptainError> {
    let tree = c.task_tree(&TaskTreeParams {
        root_id: Some(root_id.to_owned()),
        ..TaskTreeParams::default()
    })?;
    if tree.nodes.iter().filter(|n| is_live_node(n)).count() < 2 {
        return Ok(false);
    }
    let prose = c
        .plan_get(root_id)?
        .plan
        .map(|p| p.prose)
        .unwrap_or_default();
    Ok(prose.trim().is_empty())
}

fn reminder(root: &TaskNode) -> String {
    let id = short_id(&root.task.id);
    format!(
        "[plan not submitted] Your draft plan \"{}\" ({id}) changed in your last turn, but you did not submit it: the person has not been asked to review it and no plan check ran. If the tree is complete, write its prose unless it has some (`capi plan prose {id} --prose-file <file> --expect-version <v from capi plan show {id} --json>`: goal, approach, trade-offs, risks), then run `capi plan submit {id} --note \"<what to look at>\"` and act on the plan check as usual. If you are still building it or waiting for the person, reply \"ok\": it goes to their Needs you as it is when your next turn ends.",
        root.task.title
    )
}

/// `/approv|批准/i`.
fn asks_for_approval(body: &str) -> bool {
    body.to_lowercase().contains("approv") || body.contains("批准")
}

fn review_body(root: &TaskNode, note: Option<&str>, by_person: bool) -> String {
    let id = short_id(&root.task.id);
    let n = note.map(str::trim).unwrap_or_default();
    let approve = format!(
        "Approve: capi plan approve {id} --expect-version <the top-level task's version, from capi task get {id}> (TUI: y)."
    );
    let second = if by_person {
        format!("{approve} Comment on it in the plan page (TUI: 2, then c).")
    } else {
        format!(
            "{approve} {PLAN_REVIEW_SEND_BACK} with a note: capi ask answer <this ask> --text \"...\" (TUI: n)."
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
            if w.task_changed || !w.answered.is_empty() || !w.approved.is_empty() {
                tokio::spawn(Arc::clone(&me).on_batch(w));
            }
        });
        let me = Arc::clone(&self);
        let on_run = self.rt.bus.on(move |RunChanged(run): &RunChanged| {
            if run.role == RunRole::Captain && run.state == RunState::Idle {
                let me = Arc::clone(&me);
                tokio::spawn(async move {
                    let reminders = me.file_missing().unwrap_or_else(|err| {
                        tracing::warn!(error = %err, "could not file plan reviews");
                        Vec::new()
                    });
                    for text in reminders {
                        if let Err(err) = me.rt.run_control().notify_captain(&text).await {
                            tracing::warn!(error = %err, "could not remind Captain to submit a plan");
                        }
                    }
                });
            }
        });
        self.subs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .extend([on_commit, on_run]);
        Box::pin(async move {
            if let Err(err) = self.close_stale().await {
                tracing::warn!(error = %err, "could not close plan reviews");
            }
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
#[allow(clippy::many_single_char_names)]
mod tests {
    use super::*;
    use crate::domain::CallOptions;
    use crate::testkit::{Harness, RunCall, settle};
    use serde_json::json;

    fn relayed(h: &Harness) -> Vec<String> {
        h.runs
            .calls()
            .into_iter()
            .filter_map(|c| match c {
                RunCall::Relay(t) => Some(t),
                _ => None,
            })
            .collect()
    }

    fn notified(h: &Harness) -> Vec<String> {
        h.runs
            .calls()
            .into_iter()
            .filter_map(|c| match c {
                RunCall::Notify(t) => Some(t),
                _ => None,
            })
            .collect()
    }

    /// Captain drafts a root with one subtask; returns the root id.
    async fn captain_plan(h: &Harness) -> (crate::caller::Caller, String) {
        let captain = h.agent(RunRole::Captain, None);
        let root = h
            .call_as(
                &captain,
                "task.create",
                json!({"title": "plan", "brief": "b", "acceptance": "a"}),
                CallOptions::default(),
            )
            .await
            .unwrap()["task"]["id"]
            .as_str()
            .unwrap()
            .to_owned();
        h.call_as(
            &captain,
            "task.create",
            json!({"title": "step", "brief": "b", "acceptance": "a", "parentId": root}),
            CallOptions::default(),
        )
        .await
        .unwrap();
        (captain, root)
    }

    async fn write_prose(h: &Harness, captain: &crate::caller::Caller, root: &str) {
        h.call_as(
            captain,
            "plan.setProse",
            json!({"id": root, "prose": "### Goal\nship it", "expectVersion": 0}),
            CallOptions::default(),
        )
        .await
        .unwrap();
    }

    async fn submit(
        h: &Harness,
        captain: &crate::caller::Caller,
        params: serde_json::Value,
    ) -> serde_json::Value {
        let root = params["id"].as_str().unwrap().to_owned();
        let has_prose = h.ok("plan.get", json!({"id": root})).await["plan"]["prose"]
            .as_str()
            .is_some_and(|p| !p.is_empty());
        if !has_prose {
            write_prose(h, captain, &root).await;
        }
        h.call_as(captain, "plan.submit", params, CallOptions::default())
            .await
            .unwrap()["ask"]
            .clone()
    }

    #[tokio::test]
    async fn submit_files_one_review_and_a_new_note_replaces_it() {
        let h = Harness::new(true).await;
        let (captain, root) = captain_plan(&h).await;
        let a = submit(&h, &captain, json!({"id": root})).await;
        assert_eq!(a["kind"], "plan_review");
        assert_eq!(a["routeTo"], "user");
        assert!(a["body"].as_str().unwrap().contains(PLAN_REVIEW_SEND_BACK));
        let again = submit(&h, &captain, json!({"id": root})).await;
        assert_eq!(again["id"], a["id"]);
        let noted = submit(&h, &captain, json!({"id": root, "note": "split step 2"})).await;
        assert_ne!(noted["id"], a["id"]);
        assert!(
            noted["body"]
                .as_str()
                .unwrap()
                .ends_with("\n---\nsplit step 2")
        );
        let old = h.ok("ask.list", json!({"taskId": root})).await;
        let states: Vec<_> = old["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|a| a["state"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(states, ["open", "dismissed"]);
        let e = h
            .call_as(
                &captain,
                "plan.submit",
                json!({"id": root}),
                CallOptions {
                    dry_run: true,
                    ..CallOptions::default()
                },
            )
            .await
            .unwrap_err();
        assert_eq!(e.code, ErrorCode::Validation);
    }

    #[tokio::test]
    async fn a_keyed_resubmission_with_a_new_note_is_one_idempotent_call() {
        let h = Harness::new(true).await;
        let (captain, root) = captain_plan(&h).await;
        let a = submit(&h, &captain, json!({"id": root})).await;
        let keyed = || CallOptions {
            idempotency_key: Some("k1".into()),
            ..CallOptions::default()
        };
        let params = json!({"id": root, "note": "finer"});
        let first = h
            .call_as(&captain, "plan.submit", params.clone(), keyed())
            .await
            .unwrap()["ask"]
            .clone();
        assert_ne!(first["id"], a["id"]);
        // A retry of the same call returns the same review and posts nothing more.
        let retry = h
            .call_as(&captain, "plan.submit", params, keyed())
            .await
            .unwrap()["ask"]
            .clone();
        assert_eq!(retry["id"], first["id"]);
        let all = h.ok("ask.list", json!({"taskId": root})).await;
        assert_eq!(all["items"].as_array().unwrap().len(), 2);
    }

    #[tokio::test]
    async fn send_back_reaches_captain_and_approval_closes_the_review() {
        let h = Harness::new(true).await;
        let (captain, root) = captain_plan(&h).await;
        let a = submit(&h, &captain, json!({"id": root})).await;
        h.ok(
            "comment.add",
            json!({"taskId": root, "field": "brief", "quote": "b", "body": "which b?"}),
        )
        .await;
        h.ok("ask.answer", json!({"id": a["id"], "text": "too coarse"}))
            .await;
        settle().await;
        let sent = relayed(&h);
        let back = sent
            .iter()
            .find(|t| t.starts_with("[plan sent back]"))
            .expect("sent back");
        assert!(back.contains("too coarse"));
        assert!(back.contains("which b?"), "open comments listed: {back}");
        // The comment waiting in the batch was listed with the send back: not sent again.
        h.domains.comments.flush().await;
        settle().await;
        assert!(!relayed(&h).iter().any(|t| t.starts_with("[plan comments]")));

        let b = submit(&h, &captain, json!({"id": root, "note": "finer"})).await;
        let v = h.ok("task.get", json!({"id": root})).await["task"]["version"].clone();
        h.ok("plan.approve", json!({"id": root, "expectVersion": v}))
            .await;
        settle().await;
        let got = h
            .store
            .query(|c| c.ask_get(b["id"].as_str().unwrap()))
            .unwrap()
            .ask;
        assert_eq!(got.state, AskState::Answered);
        assert_eq!(got.answer.as_deref(), Some(APPROVED));
        assert!(notified(&h).iter().any(|t| t.contains("was approved")));
    }

    #[tokio::test]
    async fn person_drafted_trees_get_no_send_back_and_comments_batch_to_captain() {
        let h = Harness::new(true).await;
        let root = h
            .ok(
                "task.create",
                json!({"title": "mine", "brief": "b", "acceptance": "a", "phase": "draft"}),
            )
            .await["task"]["id"]
            .as_str()
            .unwrap()
            .to_owned();
        let captain = h.agent(RunRole::Captain, None);
        let a = submit(&h, &captain, json!({"id": root})).await;
        let body = a["body"].as_str().unwrap();
        assert!(body.contains("Comment on it in the plan page"), "{body}");
        assert!(!body.contains(PLAN_REVIEW_SEND_BACK));
        assert!(!h.domains.reviews.captain_draft(&root).unwrap());

        h.ok(
            "comment.add",
            json!({"taskId": root, "field": "title", "quote": "mine", "body": "rename"}),
        )
        .await;
        h.ok(
            "comment.add",
            json!({"taskId": root, "field": "node", "quote": "", "body": "and\nsplit"}),
        )
        .await;
        settle().await;
        assert!(relayed(&h).is_empty(), "batched, not sent at once");
        h.domains.comments.flush().await;
        let sent = relayed(&h);
        assert_eq!(sent.len(), 1, "{sent:?}");
        assert!(sent[0].starts_with("[plan comments] The user commented on the plan:"));
        assert!(sent[0].contains("on \"mine\""));
        assert!(
            sent[0].contains("· title:\n  > mine\n  rename"),
            "{}",
            sent[0]
        );
        assert!(sent[0].contains("  and\n  split"));
    }

    #[tokio::test]
    async fn approving_answers_a_leaders_approval_question() {
        let h = Harness::new(true).await;
        let (_, root) = captain_plan(&h).await;
        let leader = h.agent(RunRole::Leader, Some(&root));
        let ask = |body: &'static str| {
            h.call_as(
                &leader,
                "ask.create",
                json!({"body": body, "taskId": root, "routeTo": "user"}),
                CallOptions::default(),
            )
        };
        let q = ask("Please approve the drafts below").await.unwrap()["ask"]["id"].clone();
        let other = ask("Which database?").await.unwrap()["ask"]["id"].clone();
        let v = h.ok("task.get", json!({"id": root})).await["task"]["version"].clone();
        h.ok("plan.approve", json!({"id": root, "expectVersion": v}))
            .await;
        settle().await;
        let get = |id: &serde_json::Value| {
            h.store
                .query(|c| c.ask_get(id.as_str().unwrap()))
                .unwrap()
                .ask
        };
        let q = get(&q);
        assert_eq!(q.state, AskState::Answered);
        assert_eq!(
            q.answer.as_deref(),
            Some("Approved: the person approved this plan.")
        );
        assert_eq!(get(&other).state, AskState::Open);
    }

    #[tokio::test]
    async fn the_net_files_a_review_when_captain_goes_idle() {
        let h = Harness::new(true).await;
        let (_, root) = captain_plan(&h).await;
        let run = h
            .store
            .query(captain_core::Core::runs_active)
            .unwrap()
            .into_iter()
            .find(|r| r.run.role == RunRole::Captain)
            .unwrap()
            .run;
        let idle = captain_core::Run {
            state: RunState::Idle,
            ..run
        };
        h.rt.bus.emit(&RunChanged(idle.clone()));
        settle().await;
        let asks = h.ok("ask.list", json!({"taskId": root})).await;
        assert!(
            asks["items"].as_array().unwrap().is_empty(),
            "a reminder first"
        );
        let notes = notified(&h);
        assert!(
            notes
                .iter()
                .any(|t| t.starts_with("[plan not submitted]") && t.contains("plan prose")),
            "{notes:?}"
        );
        h.rt.bus.emit(&RunChanged(idle.clone()));
        settle().await;
        let asks = h.ok("ask.list", json!({"taskId": root})).await;
        assert_eq!(asks["items"].as_array().unwrap().len(), 1);
        h.rt.bus.emit(&RunChanged(idle));
        settle().await;
        let asks = h.ok("ask.list", json!({"taskId": root})).await;
        assert_eq!(
            asks["items"].as_array().unwrap().len(),
            1,
            "one open review is enough"
        );
    }

    #[tokio::test]
    async fn captain_submits_a_split_only_with_prose() {
        let h = Harness::new(true).await;
        let (captain, root) = captain_plan(&h).await;
        let err = h
            .call_as(
                &captain,
                "plan.submit",
                json!({"id": root}),
                CallOptions::default(),
            )
            .await
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::Validation);
        assert!(err.message.contains("no prose"), "{}", err.message);
        write_prose(&h, &captain, &root).await;
        let ask = submit(&h, &captain, json!({"id": root})).await;
        assert_eq!(ask["kind"], "plan_review");
    }

    #[test]
    fn approval_wording() {
        assert!(asks_for_approval("Please APPROVE the drafts"));
        assert!(asks_for_approval("请批准"));
        assert!(!asks_for_approval("which db?"));
    }
}
