//! plan.check (#109): when Luke splits a task by hand, a headless reviewer reads the split and
//! leaves its findings as comments on the nodes they concern. It never changes the tree: what to do
//! about a finding is the person's call on their own split, Captain's on a draft Captain made (it
//! fixes what it agrees with before the person reviews; whoever ran the check, Captain hears the
//! result).
//!
//! The checker calls `capi plan finding` once per problem and `capi plan checked` at the end. A
//! turn that ends without `checked` is run once more, fresh, as a verifier's is; findings it
//! already left stay.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use captain_adapters::{Origin, PermissionMode, RunPolicy};
use captain_core::domains::tasks::{LogParams, TaskTreeParams};
use captain_core::{
    AddCommentParams, CommentField, CommentListParams, CommentThreadState, Core, Run, RunPurpose,
    RunRole, RunState, TaskDep, TaskNode,
};
use captain_protocol::{CaptainError, ErrorCode};
use serde::{Deserialize, Serialize};

use super::is_live_node;
use super::reviews::{PlanReviews, SubmitParams};
use crate::bus::Subscription;
use crate::domain::{BoxFuture, Call, Domain, Registry};
use crate::domains::git::Worktrees;
use crate::domains::git::worktrees::TaskPlace;
use crate::domains::verify::verifier_model;
use crate::run_control::{RunChanged, StartRunRequest, StopOptions, git_writes, short_id};
use crate::runtime::Runtime;
use crate::store::Store;

/// A plan checker reads the split and the code it is about; it writes nothing but its findings
/// (#109: "never edits the tree"). Like a leader, its directory and git are read-only, so its Bash
/// can explore (ls, git log, grep) but not change anything; nothing it runs waits for a person. It
/// is started with the verifier role (the same read-only reviewer, judging a plan, not a diff) and
/// purpose `plan_check`, so nothing shows it as an acceptance check.
#[must_use]
pub fn checker_policy() -> RunPolicy {
    RunPolicy {
        allowed_tools: Some(["Bash", "Read", "Grep", "Glob"].map(String::from).to_vec()),
        deny_rules: Some(git_writes()),
        permission_mode: Some(PermissionMode::DontAsk),
        read_only_cwd: Some(true),
        no_user_mcp: Some(true),
        ..RunPolicy::default()
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CheckParams {
    pub id: String,
    pub model: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FindingParams {
    pub task_id: String,
    pub kind: String,
    #[serde(default)]
    pub field: Option<CommentField>,
    pub quote: Option<String>,
    pub body: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CheckedParams {
    pub summary: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Started {
    pub task_id: String,
    pub run_id: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Counted {
    pub task_id: String,
    pub findings: u32,
}

/// An open finding left by an earlier check.
#[derive(Debug, Clone)]
pub struct EarlierFinding {
    pub task_id: String,
    pub kind: String,
    pub body: String,
}

#[derive(Debug, Clone)]
struct Check {
    task_id: String,
    run_id: String,
    /// The checked task and every live node below it: the only nodes findings may point at.
    nodes: HashSet<String>,
    findings: u32,
    /// Who asked: a Captain or leader run hears the result; a person reads it on the nodes.
    requester: String,
    model: String,
    brief: String,
    retried: bool,
    /// `plan checked` ran: the result is recorded, but the run keeps its turn until it goes idle.
    /// Stopping it at once lost the turn's cost (the result event never came, Mac mini 12/17) and
    /// refused the findings it still sent after `checked` in the same command.
    done: bool,
}

#[derive(Debug, Default)]
struct State {
    by_run: HashMap<String, Check>,
    /// Trees already checked on submit. Once per tree: Haiku Captain fixed the findings,
    /// resubmitted, got a fresh check with new findings, and looped eight times (~$0.5) on the Mac
    /// mini (#194). In memory on purpose: after a daemon restart one more check is cheap, and an
    /// explicit `capi plan check` (or K in the TUI) still runs any time.
    checked_on_submit: HashSet<String>,
    /// Checks being started: a second check of the same tree is refused while the first starts.
    starting: HashSet<String>,
    sub: Option<Subscription>,
}

#[derive(Debug)]
pub struct PlanCheck {
    rt: Arc<Runtime>,
    store: Arc<Store>,
    worktrees: Arc<Worktrees>,
    reviews: Arc<PlanReviews>,
    on_submit: bool,
    state: Mutex<State>,
}

impl PlanCheck {
    #[must_use]
    pub fn new(
        rt: Arc<Runtime>,
        store: Arc<Store>,
        worktrees: Arc<Worktrees>,
        reviews: Arc<PlanReviews>,
    ) -> Arc<Self> {
        let on_submit = rt.config.flag("CAPTAIN_PLAN_CHECK_ON_SUBMIT");
        Arc::new(Self {
            rt,
            store,
            worktrees,
            reviews,
            on_submit,
            state: Mutex::new(State::default()),
        })
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub async fn check(
        &self,
        id: &str,
        model: Option<String>,
        actor: &str,
    ) -> Result<Started, CaptainError> {
        let (task, live, deps, parent, prose, earlier) = self.store.query(|c| {
            let task = c.task_get(id)?.task;
            if !is_live_node(&task) {
                return Err(CaptainError::new(
                    ErrorCode::Validation,
                    format!("task {} is archived or cancelled", short_id(&task.task.id)),
                ));
            }
            let tree = c.task_tree(&TaskTreeParams {
                root_id: Some(task.task.id.clone()),
                ..TaskTreeParams::default()
            })?;
            let live: Vec<TaskNode> = tree.nodes.into_iter().filter(is_live_node).collect();
            if live.len() < 2 {
                return Err(CaptainError::new(
                    ErrorCode::Validation,
                    format!("task {} has no subtasks to check", short_id(&task.task.id)),
                )
                .with_hint("split it first (capi task new … --parent), then check the split"));
            }
            let parent = match &task.task.parent_id {
                Some(p) => Some(c.task_get(p)?.task),
                None => None,
            };
            let prose = c
                .plan_get(&task.task.id)?
                .plan
                .map(|p| p.prose)
                .unwrap_or_default();
            let earlier = open_findings(c, &task.task.id)?;
            Ok((task, live, tree.deps, parent, prose, earlier))
        })?;
        let ids: HashSet<String> = live.iter().map(|n| n.task.id.clone()).collect();
        {
            let mut st = self.lock();
            let busy = st
                .by_run
                .values()
                .map(|c| {
                    (
                        c.task_id.clone(),
                        c.run_id.clone(),
                        c.nodes.contains(&task.task.id),
                    )
                })
                .chain(
                    st.starting
                        .iter()
                        .map(|t| (t.clone(), String::new(), false)),
                )
                .find(|(t, _, covers)| *covers || ids.contains(t));
            if let Some((t, run, _)) = busy {
                let running = if run.is_empty() {
                    "starting".to_owned()
                } else {
                    short_id(&run)
                };
                return Err(CaptainError::new(
                    ErrorCode::Conflict,
                    format!(
                        "a plan check of {} is already running ({running})",
                        short_id(&t)
                    ),
                )
                .with_hint("wait for it: its findings appear as comments on the nodes"));
            }
            st.starting.insert(task.task.id.clone());
        }
        let started = self
            .start_check(
                &task,
                &live,
                &deps,
                parent.as_ref(),
                &prose,
                &earlier,
                model,
                actor,
            )
            .await;
        self.lock().starting.remove(&task.task.id);
        let (run, check) = started?;
        let used = check.model.clone();
        self.lock().by_run.insert(run.id.clone(), check);
        self.note(
            &task.task.id,
            &format!("plan check started ({used}, run {})", short_id(&run.id)),
        );
        Ok(Started {
            task_id: task.task.id,
            run_id: run.id,
        })
    }

    #[allow(clippy::too_many_arguments)]
    async fn start_check(
        &self,
        task: &TaskNode,
        live: &[TaskNode],
        deps: &[TaskDep],
        parent: Option<&TaskNode>,
        prose: &str,
        earlier: &[EarlierFinding],
        model: Option<String>,
        actor: &str,
    ) -> Result<(Run, Check), CaptainError> {
        let place = self.worktrees.place(&task.task.id).await?;
        let plain = matches!(place, TaskPlace::Plain { .. });
        let used = model.unwrap_or_else(|| verifier_model(&self.rt.config));
        let brief = checker_brief(&task.task.id, live, deps, parent, plain, earlier, prose);
        let mut req = StartRunRequest::new(
            &task.task.id,
            RunRole::Verifier,
            brief.clone(),
            used.clone(),
        );
        req.purpose = Some(RunPurpose::PlanCheck);
        req.cwd = Some(place.path().to_owned());
        req.policy = Some(checker_policy());
        let run = self.rt.run_control().start_run(req, actor).await?;
        let check = Check {
            task_id: task.task.id.clone(),
            run_id: run.id.clone(),
            nodes: live.iter().map(|n| n.task.id.clone()).collect(),
            findings: 0,
            requester: actor.to_owned(),
            model: used,
            brief,
            retried: false,
            done: false,
        };
        Ok((run, check))
    }

    /// After Captain submits a plan for review: check it once, so the person sees the findings
    /// next to the plan, and Captain hears them and can fix the plan before the person gets to it
    /// (Mac mini 12/17: Haiku Captain wrote "first the backend, then the page" and added no
    /// dependency). A check already running on that tree is enough, and so is one earlier submit
    /// check of it; a failure to start is logged, never the submit's problem.
    pub async fn after_submit(&self, root_id: &str, actor: &str) {
        if !self.on_submit || actor != "captain" {
            return;
        }
        {
            let mut st = self.lock();
            if st.checked_on_submit.contains(root_id)
                || st.by_run.values().any(|c| c.nodes.contains(root_id))
            {
                return;
            }
            st.checked_on_submit.insert(root_id.to_owned());
        }
        if let Err(err) = self.check(root_id, None, actor).await {
            tracing::warn!(task = root_id, error = %err, "could not check a submitted plan");
        }
    }

    /// plan.finding by the checker itself.
    pub fn finding(&self, run_id: &str, p: FindingParams) -> Result<Counted, CaptainError> {
        let (check_task, nodes) = {
            let st = self.lock();
            let check = check_of(&st, run_id)?;
            (check.task_id.clone(), check.nodes.clone())
        };
        let task = self.store.query(|c| c.task_get(&p.task_id))?.task;
        let id = task.task.id.clone();
        if !nodes.contains(&id) {
            return Err(CaptainError::new(
                ErrorCode::Validation,
                format!(
                    "task {} is not part of the split you are checking",
                    short_id(&id)
                ),
            )
            .with_hint(format!(
                "point at {} or a task below it",
                short_id(&check_task)
            )));
        }
        let field = p.field.unwrap_or(CommentField::Node);
        let quote = match field {
            CommentField::Node => None,
            f => Some(checked_quote(&task, f, p.quote.as_deref())?),
        };
        let cp = AddCommentParams {
            task_id: id.clone(),
            field,
            quote,
            prefix: None,
            suffix: None,
            body: p.body,
            label: Some(p.kind),
        };
        // A #161 comment thread authored by the checker run: not routed to agents (only the
        // user's are).
        self.store
            .command_as(&format!("run:{run_id}"), |c, ctx| c.comment_add(ctx, &cp))?;
        let mut st = self.lock();
        let findings = st.by_run.get_mut(run_id).map_or(0, |c| {
            c.findings += 1;
            c.findings
        });
        Ok(Counted {
            task_id: id,
            findings,
        })
    }

    /// plan.checked by the checker itself: the check is over.
    pub fn checked(self: &Arc<Self>, run_id: &str, summary: &str) -> Result<Counted, CaptainError> {
        let check = {
            let mut st = self.lock();
            let check = st.by_run.get_mut(run_id).ok_or_else(not_a_checker)?;
            if check.done {
                return Err(CaptainError::new(
                    ErrorCode::Conflict,
                    "this plan check already has its summary",
                ));
            }
            check.done = true;
            check.clone()
        };
        self.finish(
            &check,
            &format!("plan check done: {}. {summary}", count(check.findings)),
        );
        Ok(Counted {
            task_id: check.task_id,
            findings: check.findings,
        })
    }

    fn on_run_changed(self: &Arc<Self>, run: &Run) {
        // A headless checker goes idle after its one turn; without `checked` by then it never
        // will.
        if run.state != RunState::Idle && !run.state.is_terminal() {
            return;
        }
        let Some(check) = self.lock().by_run.remove(&run.id) else {
            return;
        };
        let me = Arc::clone(self);
        let run = run.clone();
        tokio::spawn(async move {
            if let Err(err) = me.after_turn(check, run).await {
                tracing::error!(error = %err, "plan check could not finish");
            }
        });
    }

    async fn after_turn(self: &Arc<Self>, check: Check, run: Run) -> Result<(), CaptainError> {
        self.stop_quietly(&run.id).await;
        if check.done {
            return Ok(());
        }
        if !check.retried {
            tracing::warn!(
                task = check.task_id,
                "plan checker ended without `plan checked`; starting it again"
            );
            let mut req = StartRunRequest::new(
                &check.task_id,
                RunRole::Verifier,
                format!(
                    "{}\n\n{}",
                    check.brief,
                    retry_note(check.findings, &check.task_id)
                ),
                check.model.clone(),
            );
            req.purpose = Some(RunPurpose::PlanCheck);
            req.cwd = Some(run.cwd.clone());
            req.policy = Some(checker_policy());
            let again = self.rt.run_control().start_run(req, "system").await?;
            self.lock().by_run.insert(
                again.id.clone(),
                Check {
                    run_id: again.id,
                    retried: true,
                    ..check
                },
            );
            return Ok(());
        }
        self.finish(
            &check,
            &format!(
                "plan check stopped without a summary (run {}): {} left on the nodes",
                short_id(&run.id),
                count(check.findings)
            ),
        );
        Ok(())
    }

    /// Record the outcome on the checked task, tell an agent that asked.
    fn finish(self: &Arc<Self>, check: &Check, text: &str) {
        self.note(&check.task_id, text);
        // The dock drops ids from system lines: the title is what a person reads there.
        let title = self
            .store
            .query(|c| c.task_get(&check.task_id))
            .map(|t| t.task.task.title)
            .unwrap_or_default();
        let head = format!("Plan check of \"{title}\" ({}): {text}", check.task_id);
        let from_run = check.requester.starts_with("run:");
        let own = !from_run && self.captain_draft(&check.task_id);
        let hint = findings_hint(&check.task_id);
        let rc = Arc::clone(&self.rt);
        if check.requester == "captain" || own {
            let message = if own {
                let who = if check.requester == "captain" {
                    ""
                } else {
                    "The person ran this check on your draft. "
                };
                format!("{head}\n{}", own_draft_steps(check, who))
            } else {
                format!("{head}\n{hint} Nothing in the tree was changed.")
            };
            tokio::spawn(async move {
                if let Err(err) = rc.run_control().notify_captain(&message).await {
                    tracing::warn!(error = %err, "could not tell Captain a plan check ended");
                }
            });
            return;
        }
        let Some(to) = check.requester.strip_prefix("run:").map(str::to_owned) else {
            return;
        };
        let message = format!("[captain] {head}\n{hint} Nothing in the tree was changed.");
        tokio::spawn(async move {
            if let Err(err) = rc
                .run_control()
                .send_to_run(&to, &message, Origin::System)
                .await
            {
                tracing::warn!(run = to, error = %err, "could not tell the run that asked for a plan check");
            }
        });
    }

    fn captain_draft(&self, task_id: &str) -> bool {
        self.reviews.captain_draft(task_id).unwrap_or_else(|err| {
            tracing::warn!(task = task_id, error = %err, "could not tell who drafted a checked plan");
            false
        })
    }

    fn note(&self, task_id: &str, text: &str) {
        let p = LogParams {
            id: task_id.to_owned(),
            kind: "note".into(),
            text: text.to_owned(),
        };
        if let Err(err) = self
            .store
            .command_as("system", |c, ctx| c.task_log(ctx, &p))
        {
            tracing::warn!(task = task_id, error = %err, "could not log on the checked task");
        }
    }

    async fn stop_quietly(&self, run_id: &str) {
        let live = self
            .store
            .query(|c| c.run_get(run_id))
            .map(|r| r.run.state.is_live());
        match live {
            Ok(true) => {
                let opts = StopOptions {
                    finished: true,
                    ..StopOptions::default()
                };
                if let Err(err) = self.rt.run_control().stop_run(run_id, opts).await {
                    tracing::warn!(run = run_id, error = %err, "could not stop a plan checker");
                }
            }
            Ok(false) => {}
            Err(err) => tracing::warn!(run = run_id, error = %err, "could not stop a plan checker"),
        }
    }
}

fn not_a_checker() -> CaptainError {
    CaptainError::new(
        ErrorCode::Forbidden,
        "plan.finding and plan.checked are for a running plan check",
    )
    .with_hint("only the checker that `capi plan check` started records findings")
}

fn check_of<'a>(st: &'a State, run_id: &str) -> Result<&'a Check, CaptainError> {
    st.by_run.get(run_id).ok_or_else(not_a_checker)
}

/// A quote must be in its field exactly once: one that is not there would be an orphan from birth
/// (#161); one that is there twice would point at either.
fn checked_quote(
    task: &TaskNode,
    field: CommentField,
    quote: Option<&str>,
) -> Result<String, CaptainError> {
    let name = field.as_str();
    let id = short_id(&task.task.id);
    let quote = quote.map(str::trim).unwrap_or_default();
    if quote.is_empty() {
        return Err(CaptainError::new(
            ErrorCode::Validation,
            format!("--quote is required with --field {name}"),
        )
        .with_hint("copy the exact words from that field, or use --field node"));
    }
    let text = match field {
        CommentField::Title => &task.task.title,
        CommentField::Brief => &task.task.brief,
        _ => &task.task.acceptance,
    };
    let n = text.matches(quote).count();
    if n > 1 {
        return Err(CaptainError::new(
            ErrorCode::Validation,
            format!("\"{quote}\" appears more than once in the {name} of {id}"),
        )
        .with_hint("quote a few more words so it is unique, or use --field node"));
    }
    if n == 0 {
        return Err(CaptainError::new(
            ErrorCode::Validation,
            format!("the {name} of {id} does not contain \"{quote}\""),
        )
        .with_hint("copy a few words exactly as they appear, or use --field node"));
    }
    Ok(quote.to_owned())
}

/// Findings from earlier checks still open under the task: the next checker must not repeat them.
fn open_findings(c: &Core, task_id: &str) -> Result<Vec<EarlierFinding>, CaptainError> {
    Ok(c.comment_list(&CommentListParams {
        root_id: Some(task_id.to_owned()),
        state: Some(CommentThreadState::Open),
        ..CommentListParams::default()
    })?
    .into_iter()
    .filter(|t| {
        t.label.is_some()
            && t.comments
                .first()
                .is_some_and(|c| c.author.starts_with("run:"))
    })
    .map(|t| EarlierFinding {
        task_id: t.task_id,
        kind: t.label.unwrap_or_default(),
        body: t
            .comments
            .into_iter()
            .next()
            .map(|c| c.body)
            .unwrap_or_default(),
    })
    .collect())
}

fn findings_hint(task_id: &str) -> String {
    format!(
        "Read them: `capi comment list --root-id {task_id} --state open` (author = the checker run, label = kind)."
    )
}

fn count(n: u32) -> String {
    if n == 1 {
        "1 finding".into()
    } else {
        format!("{n} findings")
    }
}

/// What Captain does with findings on its own draft. Told only to read them, Haiku Captain listed
/// six to the person, asked "shall I?" and changed nothing; the plan was approved with five open
/// and an empty top-level acceptance (M4 acceptance, 12/17). The person reviews after this, so
/// fixing what it agrees with is Captain's job, not a question; what it rejects stays open with
/// its reason. That is only the default: when the person already said how to treat these findings
/// ("only report them, don't touch the tree"), an order to fix them "without asking" pushed Captain
/// against the person's words (#256), so their words come first.
fn own_draft_steps(check: &Check, who: &str) -> String {
    let root = &check.task_id;
    if check.findings == 0 {
        return format!("{who}No findings: nothing to change, and no need to reply.");
    }
    [
        format!("{who}This is your own draft and the person has not reviewed it yet. If the person already told you how to handle check findings on this plan (for example: only report them, do not change the tree or submit again), do what they said instead of the steps below. Otherwise act on the findings now, without asking them first:"),
        format!("1. Read them: `capi comment list --root-id {root} --state open` (author = the checker run, label = kind; reply to the thread id)."),
        "2. Each finding you agree with: fix the tree now (`capi task set <id> --expect-version <v> --acceptance/--brief …`, <v> from `capi task get <id> --json`; `capi task block <first> <then>` for order, `capi task new … --parent <id>` to split), then `capi comment reply <thread> --body \"<what you changed>\"` and `capi comment resolve <thread>`.".to_owned(),
        "3. Each one you disagree with, or that only the person can decide: `capi comment reply <thread> --body \"<your reason, or the question for them>\"` and leave it open.".to_owned(),
        "4. Then tell the person in two or three lines what you fixed and what is left for them. The plan stays in their Needs you: do not submit it again for these fixes.".to_owned(),
    ]
    .join("\n")
}

fn retry_note(n: u32, task_id: &str) -> String {
    let left = if n == 0 {
        "It left no findings.".to_owned()
    } else {
        format!(
            "It already left {} (`capi comment list --root-id {}` shows them): do not repeat those.",
            count(n),
            short_id(task_id)
        )
    };
    format!(
        "## Again\n\nAn earlier checker ended without running `capi plan checked`. {left} Finish the review and end with `capi plan checked`."
    )
}

/// One node as the checker sees it: id, title, size, model, dependencies, brief, acceptance.
fn node_block(n: &TaskNode, depth: usize, deps: &[TaskDep], title: &HashMap<&str, &str>) -> String {
    let after: Vec<String> = deps
        .iter()
        .filter(|d| d.blocked_id == n.task.id)
        .map(|d| {
            format!(
                "{} {}",
                short_id(&d.blocker_id),
                title
                    .get(d.blocker_id.as_str())
                    .copied()
                    .unwrap_or_default()
            )
            .trim()
            .to_owned()
        })
        .collect();
    let mut facts = vec![n.task.size.map_or_else(
        || "size: not set".to_owned(),
        |s| format!("size: {}", s.as_str()),
    )];
    if let Some(m) = &n.task.model {
        facts.push(format!("model: {m}"));
    }
    facts.push(if after.is_empty() {
        "depends on: nothing".into()
    } else {
        format!("depends on: {}", after.join("; "))
    });
    let indent = "#".repeat((depth + 3).min(6));
    let or_empty = |s: &str| {
        let t = s.trim();
        if t.is_empty() {
            "(empty)".to_owned()
        } else {
            t.to_owned()
        }
    };
    [
        format!("{indent} {} {}", short_id(&n.task.id), n.task.title),
        facts.join(" · "),
        format!("Brief:\n{}", or_empty(&n.task.brief)),
        format!("Acceptance:\n{}", or_empty(&n.task.acceptance)),
    ]
    .join("\n\n")
}

/// `s.replace(/\s+/g, ' ')`.
fn squash_ws(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_ws = false;
    for ch in s.chars() {
        if ch.is_whitespace() {
            if !in_ws {
                out.push(' ');
            }
            in_ws = true;
        } else {
            out.push(ch);
            in_ws = false;
        }
    }
    out
}

/// The checker's whole brief: the split inline, so it needs no tool to read the tree.
#[must_use]
pub fn checker_brief(
    root_id: &str,
    nodes: &[TaskNode],
    deps: &[TaskDep],
    parent: Option<&TaskNode>,
    plain: bool,
    earlier: &[EarlierFinding],
    prose: &str,
) -> String {
    let title: HashMap<&str, &str> = nodes
        .iter()
        .map(|n| (n.task.id.as_str(), n.task.title.as_str()))
        .collect();
    let mut depth: HashMap<&str, usize> = HashMap::new();
    let blocks: Vec<String> = nodes
        .iter()
        .map(|n| {
            let d = if n.task.id == root_id {
                0
            } else {
                let p = n.task.parent_id.as_deref().unwrap_or(root_id);
                depth.get(p).copied().unwrap_or(0) + 1
            };
            depth.insert(n.task.id.as_str(), d);
            node_block(n, d, deps, &title)
        })
        .collect();
    let root_title = nodes
        .iter()
        .find(|n| n.task.id == root_id)
        .map_or_else(|| short_id(root_id), |n| n.task.title.clone());
    let look = [
        "## What to look for",
        "- missing_work: something the top task needs that no subtask covers (tests, migrations, docs, wiring the pieces together, cleanup).",
        "- dependency: a subtask that needs another one’s output but could start before it; or a dependency that is not needed and only slows the plan.",
        "- granularity: a subtask far bigger than its siblings (should be split), or several tiny ones that are really one task.",
        "- unverifiable: acceptance that is empty, or that nobody could check (\"works well\", \"clean code\"): say what to run or look at instead.",
        "- parallel: subtasks chained by dependencies that could run at the same time.",
        "- unclear: a brief another agent could not act on without asking (which file, which API, what output).",
        "- unclear, too: several numbered acceptance criteria on one line (\"1. … 2. … 3. …\"); ask for each on its own line.",
        "- order: the prose or a brief says one part comes before another (\"first the API, then the page\", \"after the schema is in\"), but no \"depends on\" below enforces it, so both would start at the same time. Put it on the task that must wait and name what it should depend on. This is the most common mistake: check every sentence that implies an order.",
        if plain {
            "This work has no repository; you start in its shared folder, which may be empty. Judge the plan from what it says."
        } else {
            "You start in the repository the work will happen in. Read code to check the plan against it (what exists, what would also have to change); you cannot change anything here."
        },
        "Report only real problems, most important first; at most about ten. A sound split may get none.",
    ]
    .join("\n");
    let report = [
        "## How to report",
        "For each problem, run once (the task id is the short id in the heading):",
        "`capi plan finding <task id> --kind <missing_work|dependency|granularity|unverifiable|parallel|unclear|order> --body \"<what is wrong, and what to change>\"`",
        "To point at specific words, add `--field <title|brief|acceptance> --quote \"<words copied exactly from that field>\"`. Missing work belongs on the task that should hold it, or on the top task.",
        "When you are done, run exactly once, even if you found nothing:",
        "`capi plan checked --summary \"<one or two sentences: is this split ready to run?>\"`",
    ]
    .join("\n\n");
    let parts = [
        format!("# Check the plan: {root_title}"),
        "This task was split into subtasks, by a person or by Captain. Agents will run each leaf on its own, in dependency order, knowing only its own brief and acceptance (and a short summary of its parent). Review the split before it runs and leave findings where they apply. You do not change the plan; the person decides what to do with your findings.".to_owned(),
        parent.map_or_else(String::new, |p| {
            format!(
                "## Context: the task above it\n\n{} {}\n\n{}",
                short_id(&p.task.id),
                p.task.title,
                p.task.brief.trim()
            )
        }),
        if prose.trim().is_empty() {
            String::new()
        } else {
            format!(
                "## The plan's prose\n\nWhat the planner wrote about the approach. It is context for the split, and a promise the split must keep: any order it describes must be a dependency below.\n\n{}",
                prose.trim()
            )
        },
        format!(
            "## The split\n\nThe first section is the task being split; the ones below are its subtasks, nested by heading level.\n\n{}",
            blocks.join("\n\n")
        ),
        look,
        if earlier.is_empty() {
            String::new()
        } else {
            format!(
                "## Already reported\n\nEarlier checks left these findings, still open (the person has not dealt with them yet). Do not report them again, even in other words; report only what they miss. If one no longer holds because the plan changed, say so in your summary.\n\n{}",
                earlier
                    .iter()
                    .map(|f| format!("- {} [{}] {}", short_id(&f.task_id), f.kind, squash_ws(&f.body)))
                    .collect::<Vec<_>>()
                    .join("\n")
            )
        },
        report,
    ];
    parts
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n")
}

impl Domain for PlanCheck {
    fn name(&self) -> &'static str {
        "plan-check"
    }

    fn register(self: Arc<Self>, reg: &mut Registry) -> Result<(), CaptainError> {
        let me = Arc::clone(&self);
        reg.method("plan.submit", move |p: SubmitParams, call: Call| {
            let me = Arc::clone(&me);
            async move {
                if call.opts.dry_run {
                    return Err(CaptainError::new(
                        ErrorCode::Validation,
                        "plan.submit has no dry run",
                    ));
                }
                let ask = me.reviews.submit(&call, &p)?;
                if let Some(root) = ask.task_id.clone() {
                    let actor = call.caller.actor.clone();
                    let me = Arc::clone(&me);
                    tokio::spawn(async move { me.after_submit(&root, &actor).await });
                }
                Ok(serde_json::json!({ "ask": ask }))
            }
        })?;
        let me = Arc::clone(&self);
        reg.method("plan.check", move |p: CheckParams, call: Call| {
            let me = Arc::clone(&me);
            async move {
                if call.opts.dry_run {
                    return Err(CaptainError::new(
                        ErrorCode::Validation,
                        "plan.check has no dry run: it starts a reviewer",
                    ));
                }
                me.check(&p.id, p.model, &call.caller.actor).await
            }
        })?;
        let me = Arc::clone(&self);
        reg.sync("plan.finding", move |p: FindingParams, call: &Call| {
            let run = call.caller.run.as_ref().ok_or_else(|| {
                CaptainError::new(ErrorCode::Forbidden, "plan.finding is for plan checkers")
            })?;
            me.finding(&run.id, p)
        })?;
        let me = Arc::clone(&self);
        reg.sync("plan.checked", move |p: CheckedParams, call: &Call| {
            let run = call.caller.run.as_ref().ok_or_else(|| {
                CaptainError::new(ErrorCode::Forbidden, "plan.checked is for plan checkers")
            })?;
            me.checked(&run.id, &p.summary)
        })
    }

    fn start(self: Arc<Self>) -> BoxFuture<'static, Result<(), CaptainError>> {
        let me = Arc::clone(&self);
        let sub = self
            .rt
            .bus
            .on(move |RunChanged(run): &RunChanged| me.on_run_changed(run));
        self.lock().sub = Some(sub);
        Box::pin(async { Ok(()) })
    }

    fn stop(self: Arc<Self>) -> BoxFuture<'static, ()> {
        self.lock().sub = None;
        Box::pin(async {})
    }
}

#[cfg(test)]
#[allow(clippy::many_single_char_names)]
mod tests {
    use super::*;
    use crate::caller::{Caller, CallerRun};
    use crate::domain::CallOptions;
    use crate::testkit::{Harness, RunCall, settle};
    use serde_json::json;

    async fn split(h: &Harness) -> (String, String) {
        let root = h
            .ok(
                "task.create",
                json!({"title": "root", "brief": "build it", "acceptance": "tests pass"}),
            )
            .await["task"]["id"]
            .as_str()
            .unwrap()
            .to_owned();
        let child = h
            .ok(
                "task.create",
                json!({"title": "api", "brief": "first the api, then the page", "acceptance": "", "parentId": root}),
            )
            .await["task"]["id"]
            .as_str()
            .unwrap()
            .to_owned();
        (root, child)
    }

    fn starts(h: &Harness) -> Vec<StartRunRequest> {
        h.runs
            .calls()
            .into_iter()
            .filter_map(|c| match c {
                RunCall::Start(r) => Some(r),
                _ => None,
            })
            .collect()
    }

    fn checker(run_id: &str, task: &str) -> Caller {
        Caller {
            token: None,
            actor: format!("run:{run_id}"),
            kind: captain_protocol::Role::Verifier,
            run: Some(CallerRun {
                id: run_id.to_owned(),
                role: captain_protocol::Role::Verifier,
                task_id: Some(task.to_owned()),
                trial_id: None,
            }),
        }
    }

    async fn run_state(h: &Harness, run_id: &str, state: RunState) {
        let run = h.store.query(|c| c.run_get(run_id)).unwrap().run;
        h.rt.bus.emit(&RunChanged(Run { state, ..run }));
        settle().await;
    }

    fn notes(h: &Harness, task: &str) -> Vec<String> {
        h.store
            .query(|c| {
                c.task_history(&captain_core::domains::tasks::HistoryParams {
                    id: task.to_owned(),
                    limit: Some(100),
                    cursor: None,
                })
            })
            .unwrap()
            .items
            .into_iter()
            .map(|i| i.text)
            .collect()
    }

    #[tokio::test]
    async fn a_check_leaves_findings_and_a_note_and_never_runs_twice() {
        let h = Harness::new(true).await;
        let (root, child) = split(&h).await;
        let out = h.ok("plan.check", json!({"id": root})).await;
        let run_id = out["runId"].as_str().unwrap().to_owned();
        let req = &starts(&h)[0];
        assert_eq!(req.role, RunRole::Verifier);
        assert_eq!(req.purpose, Some(RunPurpose::PlanCheck));
        assert_eq!(req.model, "haiku");
        let policy = req.policy.clone().unwrap();
        assert_eq!(policy.read_only_cwd, Some(true));
        assert!(
            policy
                .deny_rules
                .unwrap()
                .contains(&"Bash(git commit*)".to_owned())
        );
        assert!(req.brief.contains("first the api, then the page"));
        assert!(req.brief.contains("depends on: nothing"));
        let again = h.user("plan.check", json!({"id": root})).await.unwrap_err();
        assert_eq!(again.code, ErrorCode::Conflict);

        let me = checker(&run_id, &root);
        let call = |params: serde_json::Value| {
            h.call_as(&me, "plan.finding", params, CallOptions::default())
        };
        let e = call(json!({"taskId": child, "kind": "order", "field": "brief", "quote": "the page x", "body": "b"}))
            .await
            .unwrap_err();
        assert_eq!(e.code, ErrorCode::Validation);
        let ok = call(json!({"taskId": child, "kind": "order", "field": "brief", "quote": "then the page", "body": "add a dependency"}))
            .await
            .unwrap();
        assert_eq!(ok["findings"], 1);
        let threads = h.ok("comment.list", json!({"rootId": root})).await;
        assert_eq!(threads["threads"][0]["label"], "order");
        assert_eq!(
            threads["threads"][0]["comments"][0]["author"],
            format!("run:{run_id}")
        );

        let done = h
            .call_as(
                &me,
                "plan.checked",
                json!({"summary": "nearly"}),
                CallOptions::default(),
            )
            .await
            .unwrap();
        assert_eq!(done["findings"], 1);
        assert!(
            notes(&h, &root)
                .iter()
                .any(|n| n.contains("plan check done: 1 finding. nearly"))
        );
        // The person asked: nobody is told; the run stops once its turn ends.
        run_state(&h, &run_id, RunState::Idle).await;
        assert!(
            h.runs
                .calls()
                .iter()
                .any(|c| *c == RunCall::Stop(run_id.clone()))
        );
        assert!(
            !h.runs
                .calls()
                .iter()
                .any(|c| matches!(c, RunCall::Notify(_) | RunCall::Send(..)))
        );
        // Over: a second check may start, and it is told about the open finding.
        h.ok("plan.check", json!({"id": root})).await;
        assert!(starts(&h)[1].brief.contains("## Already reported"));
    }

    #[tokio::test]
    async fn a_silent_checker_runs_once_more_then_the_check_closes() {
        let h = Harness::new(true).await;
        let (root, _) = split(&h).await;
        let leader = h.agent(RunRole::Leader, Some(&root));
        let out = h
            .call_as(
                &leader,
                "plan.check",
                json!({"id": root}),
                CallOptions::default(),
            )
            .await
            .unwrap();
        let first = out["runId"].as_str().unwrap().to_owned();
        run_state(&h, &first, RunState::Idle).await;
        let s = starts(&h);
        assert_eq!(s.len(), 2);
        assert!(s[1].brief.contains("## Again"));
        let second = h
            .store
            .query(captain_core::Core::runs_active)
            .unwrap()
            .into_iter()
            .map(|r| r.run)
            .rfind(|r| r.role == RunRole::Verifier && r.id != first)
            .unwrap();
        run_state(&h, &second.id, RunState::Exited).await;
        let n = notes(&h, &root);
        assert!(
            n.iter()
                .any(|n| n.contains("plan check stopped without a summary")),
            "{n:?}"
        );
        let leader_run = leader.run.unwrap().id;
        assert!(h.runs.calls().iter().any(|c| matches!(c, RunCall::Send(to, text) if *to == leader_run && text.starts_with("[captain] Plan check of \"root\""))));
    }

    #[tokio::test]
    async fn the_brief_nests_nodes_and_lists_dependencies() {
        let h = Harness::new(true).await;
        let id = |v: serde_json::Value| v["task"]["id"].as_str().unwrap().to_owned();
        let top = id(h
            .ok("task.create", json!({"title": "top", "acceptance": "x"}))
            .await);
        let a = id(h
            .ok("task.create", json!({"title": "a", "parentId": top}))
            .await);
        let b = id(h
            .ok("task.create", json!({"title": "b", "parentId": a}))
            .await);
        let c = id(h
            .ok("task.create", json!({"title": "c", "parentId": top}))
            .await);
        h.ok("task.addDep", json!({"blockerId": b, "blockedId": c}))
            .await;
        let tree = h
            .store
            .query(|c| {
                c.task_tree(&TaskTreeParams {
                    root_id: Some(top.clone()),
                    ..TaskTreeParams::default()
                })
            })
            .unwrap();
        let brief = checker_brief(&top, &tree.nodes, &tree.deps, None, true, &[], "");
        assert!(
            brief.contains(&format!("### {} top", short_id(&top))),
            "{brief}"
        );
        assert!(brief.contains(&format!("#### {} a", short_id(&a))));
        assert!(brief.contains(&format!("##### {} b", short_id(&b))));
        assert!(brief.contains(&format!("depends on: {} b", short_id(&b))));
        assert!(brief.contains("Brief:\n(empty)"));
        assert!(brief.contains("This work has no repository"));
        assert!(!brief.contains("## The plan's prose"));
        assert!(brief.contains("- unclear, too: several numbered acceptance criteria on one line"));
        assert!(brief.contains("ask for each on its own line"));
    }
}
