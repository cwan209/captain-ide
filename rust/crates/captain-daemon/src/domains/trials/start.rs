//! trial.start (§21.2–§21.4): check who asks and what it may cost, freeze the brief, cut one
//! worktree and branch per variant from the same commit, and start a headless worker in each.

use std::sync::Arc;
use std::time::Duration;

use captain_adapters::{Origin, RunPolicy};
use captain_core::domains::runs::{RunListParams, RunTrial};
use captain_core::domains::trials::{
    CreateTrialParams, NewTrialVariant, TrialFull, TrialVariantRow, VariantRunParams,
};
use captain_core::{AskKind, CreateAskParams, Run, RunRole, Size, TaskIntent, TrialState};
use captain_protocol::{CaptainError, ErrorCode, Role};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::budget::{self, Resolved, VariantSpec};
use super::runner::cost_of;
use super::runner::pause::Pause;
use super::runner::turn_end::Turn;
use super::{Live, Phase, Trials, last_try_number, variant_branch, variant_path};
use crate::clock::iso_from_ms;
use crate::domain::Call;
use crate::run_control::{StartRunRequest, short_id};

/// How long a finished task's worker gets to exit, in 100 ms polls: past the 5 s a stop waits before
/// it kills.
const WORKER_EXIT_POLLS: u32 = 100;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StartParams {
    pub task_id: String,
    pub variants: Option<Vec<String>>,
    pub preset: Option<String>,
    pub budget_usd: Option<f64>,
    pub verifier: Option<String>,
}

/// A leader's trial over its cap, kept until the person answers its ask.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Pending {
    pub task_id: String,
    pub resolved: Resolved,
    pub actor: String,
    pub leader_run: String,
}

fn conflict(msg: impl Into<String>) -> CaptainError {
    CaptainError::new(ErrorCode::Conflict, msg)
}

/// What every variant's worker is told on top of the frozen brief.
const TRIAL_NOTE: &str = "## This is a trial run\n\nSeveral agents do this same task independently, each in its own directory and branch, so their results can be compared. Do the whole task here. When it is done, commit your work in this directory (`git add` + `git commit`), then end your turn.\n\nDo not push, do not open a pull request, and do not change the task (`capi task set`, `capi task done`, `capi task log` and similar are refused for trial runs). If you are blocked, ask with `capi ask create`.";

#[must_use]
pub fn variant_brief(snapshot: &str) -> String {
    format!("{snapshot}\n\n{TRIAL_NOTE}")
}

fn hash(text: &str) -> String {
    use std::fmt::Write as _;
    Sha256::digest(text.as_bytes())
        .iter()
        .fold(String::new(), |mut out, b| {
            let _ = write!(out, "{b:02x}");
            out
        })
}

/// Yes, in the words a person types into an ask.
pub(crate) fn is_yes(answer: &str) -> bool {
    const YES: [&str; 27] = [
        "yes",
        "y",
        "yep",
        "ok",
        "okay",
        "sure",
        "allow",
        "approve",
        "approved",
        "go",
        "start",
        "是",
        "是的",
        "好",
        "好的",
        "好吧",
        "行",
        "可以",
        "可以的",
        "同意",
        "允许",
        "批准",
        "开始",
        "开始吧",
        "post",
        "发",
        "发吧",
    ];
    const WITH_IT: [&str; 8] = [
        "it", "this", "that", "ahead", "please", "thanks", "请", "谢谢",
    ];
    let a = answer.to_lowercase();
    if a.contains(['?', '？']) {
        return false;
    }
    let mut words = a
        .split(|c: char| c.is_whitespace() || ",，.。!！、".contains(c))
        .filter(|w| !w.is_empty());
    // One that only goes with a yes is none.
    let mut yes = false;
    words.all(|w| {
        yes |= YES.contains(&w);
        YES.contains(&w) || WITH_IT.contains(&w)
    }) && yes
}

impl Trials {
    /// Each variant's estimate from the closest history: same model, effort and task size; then
    /// same model and size; same model; then its family's floor; finally any model on tasks of
    /// this size.
    fn estimate_for(
        &self,
        variants: &[VariantSpec],
        size: Option<Size>,
    ) -> Result<budget::Estimate, CaptainError> {
        let mut found = Vec::with_capacity(variants.len());
        for v in variants {
            let m = Some(v.model.as_str());
            let e = v.effort.as_deref();
            let tries = [
                (m, e, size),
                (m, None, size),
                (m, None, None),
                (None, None, size),
            ];
            let mut best = None;
            for (model, effort, size) in &tries[..3] {
                let got = self
                    .store
                    .query(|c| c.trial_avg_cost_for(*model, *effort, *size))?;
                if got.1 > 0 {
                    best = Some(got);
                    break;
                }
            }
            // No history for this model: its family's floor, a known lower bound, beats another
            // model's average (an opus variant once borrowed haiku's $0.04).
            let best = match best {
                Some(b) => budget::Found::History(b.0, b.1),
                None if budget::known_family(&v.model) => {
                    budget::Found::Floor(budget::family_floor(&v.model))
                }
                None => {
                    let (model, effort, size) = tries[3];
                    let got = self
                        .store
                        .query(|c| c.trial_avg_cost_for(model, effort, size))?;
                    budget::Found::History(got.0, got.1)
                }
            };
            found.push(best);
        }
        Ok(budget::estimate_each(&found))
    }

    pub async fn start_trial(
        self: &Arc<Self>,
        p: StartParams,
        call: &Call,
    ) -> Result<Value, CaptainError> {
        if matches!(call.caller.kind, Role::Worker | Role::Verifier) {
            return Err(CaptainError::new(
                ErrorCode::Forbidden,
                "workers and verifiers can't start trials (no trials inside trials)",
            ));
        }
        let cfg = budget::load_to_spend(&self.rt.config.home)?;
        let found = self.rt.programs.known(&self.rt.config).await;
        let resolved = budget::resolve(
            &cfg,
            p.variants.as_deref(),
            p.preset.as_deref(),
            p.budget_usd,
            p.verifier.as_deref(),
            &self.usual_verifier(found),
        )?;
        let node = self.store.query(|c| c.task_get(&p.task_id))?.task;
        if node.child_count > 0 {
            return Err(CaptainError::new(
                ErrorCode::Validation,
                format!(
                    "task {} has subtasks: trials run on leaf tasks only",
                    short_id(&node.task.id)
                ),
            ));
        }
        let task_id = node.task.id.clone();
        let estimate = self.estimate_for(&resolved.variants, node.task.size)?;
        // Before the dry run returns: a preview that passes where the real start fails misleads.
        let mut first_turn = std::collections::HashMap::new();
        for v in &resolved.variants {
            let seen = self.store.query(|c| c.trial_first_turn_cost(&v.model))?;
            first_turn.insert(v.model.clone(), seen);
        }
        budget::check_floors(&resolved.variants, resolved.budget_usd, |m| {
            first_turn.get(m).copied().flatten()
        })?;
        // `--dry-run` only estimates: no IO, no row, no ask.
        if call.opts.dry_run {
            return Ok(json!({ "trial": null, "estimate": estimate, "ask": null }));
        }
        let since = iso_from_ms(self.rt.clock.now_ms() - budget::DAY_MS);
        let spent = self.store.query(|c| c.trial_spent_since(&since))?;
        budget::check_daily(&cfg, spent, resolved.budget_usd)?;
        budget::check_estimate(
            &estimate,
            resolved.budget_usd,
            budget::remaining(&cfg, spent),
        )?;
        if call.caller.kind == Role::Leader && resolved.budget_usd > cfg.agent_max_budget_usd + 1e-9
        {
            let ask = self.ask_for_budget(&task_id, &resolved, call, cfg.agent_max_budget_usd)?;
            return Ok(json!({ "trial": null, "estimate": estimate, "ask": ask }));
        }
        let trial = self.launch(&task_id, &resolved, &call.caller.actor).await?;
        Ok(json!({ "trial": trial, "estimate": estimate, "ask": null }))
    }

    /// A leader asked for more than agents may spend alone: the person decides (§21.4).
    fn ask_for_budget(
        &self,
        task_id: &str,
        r: &Resolved,
        call: &Call,
        cap: f64,
    ) -> Result<Value, CaptainError> {
        let leader_run = call
            .caller
            .run
            .as_ref()
            .map(|run| run.id.clone())
            .unwrap_or_default();
        let variants: Vec<String> = r
            .variants
            .iter()
            .map(|v| match &v.effort {
                Some(e) => format!("{}:{e}", v.model),
                None => v.model.clone(),
            })
            .collect();
        let body = format!(
            "A leader wants to run a trial on task {} with {} (verifier {}) and a budget of ${:.2}, over the ${cap:.2} agents may start alone. Answer \"yes\" to start it; anything else declines.",
            short_id(task_id),
            variants.join(", "),
            r.verifier,
            r.budget_usd
        );
        let p = CreateAskParams {
            goes_on_with: None,
            reason: None,
            options: Vec::new(),
            body,
            task_id: Some(task_id.to_owned()),
            run_id: (!leader_run.is_empty()).then(|| leader_run.clone()),
            kind: Some(AskKind::Question),
            route_to: Some("user".into()),
            request_id: None,
        };
        let ask = self
            .store
            .command(call, |c, ctx| c.ask_create(ctx, &p))?
            .ask;
        self.pending.set(
            &ask.id,
            Pending {
                task_id: task_id.to_owned(),
                resolved: r.clone(),
                actor: call.caller.actor.clone(),
                leader_run,
            },
        );
        Ok(serde_json::to_value(ask).unwrap_or(Value::Null))
    }

    pub(crate) async fn on_pending_answer(self: &Arc<Self>, ask_id: &str, answer: &str) {
        let Some(p) = self.pending.get(ask_id) else {
            return;
        };
        self.pending.forget(ask_id);
        let note = if is_yes(answer) {
            match self.launch(&p.task_id, &p.resolved, &p.actor).await {
                Ok(t) => format!(
                    "[capi] The person approved your trial on task {}: {} started.",
                    short_id(&p.task_id),
                    t.get("id").and_then(Value::as_str).unwrap_or("it")
                ),
                Err(e) => format!(
                    "[capi] The person approved your trial on task {}, but it could not start: {e}",
                    short_id(&p.task_id)
                ),
            }
        } else {
            format!(
                "[capi] The person declined your trial on task {} ({answer}).",
                short_id(&p.task_id)
            )
        };
        // After a restart its leader goes on as another run.
        let leader = self.store.query(|c| c.run_carrying_on(&p.leader_run));
        let leader = leader.ok().flatten().map_or(p.leader_run, |r| r.id);
        if !leader.is_empty()
            && let Err(e) = self
                .rt
                .run_control()
                .send_to_run(&leader, &note, Origin::System)
                .await
        {
            tracing::warn!(error = %e, "could not tell the leader about its trial");
        }
    }

    /// Worktrees, the trial row, then one worker per variant. Returns the trial (wire form).
    pub(crate) async fn launch(
        self: &Arc<Self>,
        task_id: &str,
        r: &Resolved,
        actor: &str,
    ) -> Result<Value, CaptainError> {
        // A second start, such as a double click, took the first one's directories for leftovers
        // and removed them. It waits, and then meets the running trial.
        let lock = self.worktrees.trying(task_id);
        let _held = lock.lock().await;
        self.await_finished_worker(task_id).await?;
        self.refuse_busy(task_id)?;
        let was_cancelled = self.is_cancelled(task_id)?;
        let (repo, base_sha) = self.worktrees.trial_base(task_id).await?;
        // An earlier trial nobody picked keeps its variants' branches and worktrees: number on
        // past them, or a second trial on the task would trip over the first one's.
        let used = self
            .store
            .query(|c| c.trials_of_task(task_id))
            .map_or(0, |ts| {
                last_try_number(ts.iter().flat_map(|t| &t.variants).map(|v| &v.branch))
            });
        let mut made: Vec<(String, String)> = Vec::new();
        let mut variants = Vec::new();
        for (i, v) in r.variants.iter().enumerate() {
            let k = used + i64::try_from(i).unwrap_or(0) + 1;
            let branch = variant_branch(task_id, k);
            let path = variant_path(&self.worktrees_dir, task_id, k)
                .display()
                .to_string();
            if let Err(e) = self
                .worktrees
                .add_trial_worktree(task_id, &repo, &path, &branch, &base_sha)
                .await
            {
                self.undo_worktrees(&repo, &made).await;
                return Err(e);
            }
            made.push((path.clone(), branch.clone()));
            variants.push(NewTrialVariant {
                model: v.model.clone(),
                effort: v.effort.clone(),
                branch,
                worktree_path: path,
            });
        }
        let snapshot = match self.still_wanted(task_id, was_cancelled, &made) {
            Ok(brief) => brief,
            Err(e) => {
                self.undo_worktrees(&repo, &made).await;
                return Err(e);
            }
        };
        let params = CreateTrialParams {
            task_id: task_id.to_owned(),
            brief_hash: hash(&snapshot),
            brief_snapshot: snapshot.clone(),
            base_sha,
            budget_usd: r.budget_usd,
            verifier_model: r.verifier.clone(),
            variants,
            id: None,
        };
        let full = match self
            .store
            .command_as(actor, |c, ctx| c.trial_create(ctx, &params))
        {
            Ok(out) => out.trial,
            Err(e) => {
                self.undo_worktrees(&repo, &made).await;
                return Err(e);
            }
        };
        let trial_id = full.trial.id.clone();
        let brief = variant_brief(&snapshot);
        for row in &full.variants {
            self.start_variant(&full, row, &brief).await;
        }
        let shown = self.store.query(|c| c.trial_get(&trial_id))?;
        Ok(serde_json::to_value(shown.trial).unwrap_or(Value::Null))
    }

    pub(super) async fn start_variant(
        self: &Arc<Self>,
        full: &TrialFull,
        row: &TrialVariantRow,
        brief: &str,
    ) {
        let (trial_id, k) = (full.trial.id.as_str(), row.variant);
        if self.is_closing(trial_id) {
            return;
        }
        let mut req = StartRunRequest::new(
            &full.trial.task_id,
            RunRole::Worker,
            brief.to_owned(),
            row.model.clone(),
        );
        req.effort.clone_from(&row.effort);
        req.cwd = Some(row.worktree_path.clone());
        req.headless = true;
        req.trial = Some(RunTrial {
            trial_id: trial_id.to_owned(),
            variant: k,
        });
        // Less what earlier runs of it spent: a restart may have cut them off.
        let spent = cost_of(&self.runs_of(full, k, RunRole::Worker)).unwrap_or(0.0);
        let cap = budget::per_variant_cap(full.trial.budget_usd, full.variants.len());
        req.policy = Some(RunPolicy {
            max_budget_usd: Some((cap - spent).max(0.01)),
            ..RunPolicy::default()
        });
        match self.rt.run_control().start_run(req, "system").await {
            Ok(run) => {
                if !self.started_too_late(trial_id, &run.id).await {
                    self.follow(trial_id, k, &run);
                }
            }
            Err(e) => {
                tracing::error!(trial_id, variant = k, error = %e, "a trial variant failed to start");
                self.end_unstarted(trial_id, k, &e.to_string()).await;
            }
        }
    }

    /// `run` is the variant's worker from now on.
    pub(super) fn follow(self: &Arc<Self>, trial_id: &str, k: i64, run: &Run) {
        let key = (trial_id.to_owned(), k);
        let phase = Phase::Working {
            run: run.id.clone(),
        };
        {
            let mut st = self.lock();
            st.by_run.insert(run.id.clone(), key.clone());
            st.variants
                .entry(key)
                .and_modify(|l| {
                    l.phase = phase.clone();
                    l.turn = Turn::default();
                })
                .or_insert(Live {
                    phase,
                    tool_calls: 0,
                    budget_hit: false,
                    asked: false,
                    error: None,
                    turn: Turn::default(),
                    pause: Pause::default(),
                });
        }
        let p = VariantRunParams {
            trial_id: trial_id.to_owned(),
            variant: k,
            run_id: run.id.clone(),
        };
        if let Err(e) = self
            .store
            .command_as("system", |c, ctx| c.trial_variant_set_run(ctx, &p))
        {
            tracing::error!(trial_id, variant = k, error = %e, "could not record a variant's run");
        }
        // A fast agent can be done before it was registered here.
        if let Ok(now) = self.store.query(|c| c.run_get(&run.id)) {
            self.on_run_changed(&now.run);
        }
    }

    /// The scheduler stops a finished task's worker just after the task is done, so an Eval started
    /// in that moment was refused over a run already on its way out (CI 12/22). Wait for it. A
    /// session answering the person about the finished task is not on its way out.
    async fn await_finished_worker(&self, task_id: &str) -> Result<(), CaptainError> {
        for _ in 0..WORKER_EXIT_POLLS {
            let leaving = self.store.query(|c| {
                let intent = c.task_get(task_id)?.task.task.intent;
                if !matches!(intent, TaskIntent::Done | TaskIntent::Cancelled) {
                    return Ok(Vec::new());
                }
                Ok(c.run_list(&RunListParams {
                    task_id: Some(task_id.to_owned()),
                    live: Some(true),
                    ..RunListParams::default()
                })?
                .items)
            })?;
            if !leaving.iter().any(|r| {
                r.role == RunRole::Worker
                    && r.trial_id.is_none()
                    && !self.rt.run_control().is_follow_up(&r.id)
            }) {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        Ok(())
    }

    /// Installing dependencies takes minutes, and the person goes on meanwhile: they may have
    /// started the task or cancelled it. Returns the brief as it reads now, so that an edit counts.
    fn still_wanted(
        &self,
        task_id: &str,
        was_cancelled: bool,
        made: &[(String, String)],
    ) -> Result<String, CaptainError> {
        self.refuse_busy(task_id)?;
        if !was_cancelled && self.is_cancelled(task_id)? {
            return Err(conflict(format!(
                "task {} was cancelled while its trial was being prepared",
                short_id(task_id)
            )));
        }
        let brief = self.store.query(|c| c.task_brief(task_id))?.brief;
        for (path, _) in made {
            self.worktrees.made(std::path::Path::new(path))?;
        }
        Ok(brief)
    }

    fn is_cancelled(&self, task_id: &str) -> Result<bool, CaptainError> {
        let intent = self.store.query(|c| c.task_get(task_id))?.task.task.intent;
        Ok(intent == TaskIntent::Cancelled)
    }

    /// One trial per task at a time, and none next to a normal run of it.
    fn refuse_busy(&self, task_id: &str) -> Result<(), CaptainError> {
        let live = self.store.query(|c| {
            c.run_list(&RunListParams {
                task_id: Some(task_id.to_owned()),
                live: Some(true),
                ..RunListParams::default()
            })
        })?;
        if let Some(r) = live.items.iter().find(|r| r.trial_id.is_none()) {
            return Err(conflict(format!(
                "task {} has a live run ({}): stop it before a trial",
                short_id(task_id),
                short_id(&r.id)
            )));
        }
        let open = self
            .store
            .query(|c| c.trials_of_task(task_id))?
            .into_iter()
            // A finished one does not block: trials mostly compare models on finished tasks, where
            // nothing is picked, and its variants stay to look at under their own numbers.
            .find(|t| t.trial.state == TrialState::Running);
        if let Some(t) = open {
            return Err(conflict(format!(
                "task {} already has trial {} ({}): wait for it or stop it first",
                short_id(task_id),
                short_id(&t.trial.id),
                t.trial.state
            )));
        }
        Ok(())
    }

    /// A start that failed half-way leaves no variant worktree or branch behind.
    async fn undo_worktrees(&self, repo: &str, made: &[(String, String)]) {
        for (path, branch) in made {
            if let Err(e) = self
                .worktrees
                .remove(std::path::Path::new(path), true)
                .await
            {
                tracing::warn!(path, error = %e, "could not remove a variant worktree");
            }
            let target = crate::domains::git::worktrees::branch_target(Some(repo), branch);
            if let Err(e) = self.worktrees.delete_branch(&target).await {
                tracing::warn!(branch, error = %e, "could not delete a variant branch");
                continue;
            }
            if let Err(e) = self.worktrees.made(std::path::Path::new(path)) {
                tracing::warn!(path, error = %e, "could not forget a variant worktree");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn yes_in_the_words_people_type() {
        for a in [
            "yes",
            "Yes, go",
            "Yes.",
            "ok",
            "y",
            "allow",
            "approve it",
            "go ahead",
            "是",
            "好的",
            "可以，开始吧",
            "同意。",
            "ok, post it",
            "发吧",
        ] {
            assert!(is_yes(a), "{a}");
        }
        // More than a yes is a condition as often as not; the agent is told the words.
        for a in [
            "no",
            "not now",
            "yesterday",
            "",
            "please",
            "yes, but under $5",
            "ok, not now",
            "go away",
            "yes?",
            "好，先别开始",
            "可以 但只用 sonnet",
            "不可以",
        ] {
            assert!(!is_yes(a), "{a}");
        }
    }

    #[test]
    fn the_brief_says_how_a_variant_ends() {
        let b = variant_brief("# Add login");
        assert!(b.starts_with("# Add login"));
        assert!(b.contains("git commit"));
        assert!(b.contains("Do not push"));
    }

    #[test]
    fn later_trials_number_past_earlier_branches() {
        let b: Vec<String> = [
            "captain/t_1-try-1",
            "captain/t_1-try-3",
            "captain/t_1-try-x",
        ]
        .iter()
        .map(|s| (*s).to_owned())
        .collect();
        assert_eq!(last_try_number(b.iter()), 3);
        assert_eq!(last_try_number(std::iter::empty()), 0);
    }
}
