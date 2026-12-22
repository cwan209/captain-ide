//! The D2 half of trials as a domain: `trial.pick`, `trial.diff`, `trial.stats`, and the hourly
//! sweep that deletes unpicked branches 7 days after a pick (§21.3, §21.5, §21.6).

use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use captain_core::domains::trials::{
    PickParams, Trial, TrialFull, TrialListParams, TrialResultsParams,
};
use captain_core::{Size, TrialOutcome, TrialState, VerdictResult};
use captain_protocol::{CaptainError, ErrorCode};
use serde::{Deserialize, Serialize};

use super::carry_on::{carry_on, did_not_carry_on, refuse_moved_on, refuse_own_work};
use super::cleanup::{self, Unpicked};
use super::pick::{self, TrialPlace, VariantPlace};
use super::stats::{self, Sample, Stats};
use crate::clock::{iso_from_ms, ms_from_iso, parse_duration};
use crate::domain::{BoxFuture, Call, Domain, Registry};
use crate::domains::code::Code;
use crate::domains::code::service::CodeDiff;
use crate::domains::git::{Worktrees, branch_of, git_ok};
use crate::runtime::Runtime;
use crate::store::Store;

const SWEEP_EVERY: Duration = Duration::from_secs(3600);

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PickIn {
    trial_id: String,
    variant: i64,
    reason: String,
}

#[derive(Debug, Serialize)]
struct PickOut {
    trial: Trial,
    branch: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DiffIn {
    pub trial_id: String,
    pub a: i64,
    pub b: Option<i64>,
    pub original: Option<bool>,
    pub path: Option<String>,
    pub max_bytes: Option<usize>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StatsIn {
    pub size: Option<Size>,
    pub since: Option<String>,
    pub model: Option<String>,
}

fn not_found(msg: impl Into<String>) -> CaptainError {
    CaptainError::new(ErrorCode::NotFound, msg)
}

fn validation(msg: impl Into<String>) -> CaptainError {
    CaptainError::new(ErrorCode::Validation, msg)
}

/// `30d`, `2w`, `12h` (anything `parse_duration` reads) back from now, or an ISO time.
fn since_iso(text: &str, now_ms: i64) -> Result<String, CaptainError> {
    let t = text.trim();
    let days = |n: &str, mult: i64| n.parse::<i64>().ok().map(|n| n * mult * 86_400_000);
    let back = t
        .strip_suffix('d')
        .and_then(|n| days(n, 1))
        .or_else(|| t.strip_suffix('w').and_then(|n| days(n, 7)))
        .or_else(|| parse_duration(t));
    if let Some(ms) = back {
        return Ok(iso_from_ms(now_ms - ms));
    }
    if ms_from_iso(t).is_some() {
        return Ok(t.to_owned());
    }
    Err(validation(format!(
        "since: {text:?} is neither a duration (30d, 2w, 12h) nor an ISO time"
    )))
}

fn place_of(full: &TrialFull) -> TrialPlace {
    TrialPlace {
        id: full.trial.id.clone(),
        task_id: full.trial.task_id.clone(),
        state: full.trial.state.as_str().to_owned(),
        base_sha: full.trial.base_sha.clone(),
        picked_variant: full.trial.picked_variant,
        variants: full
            .variants
            .iter()
            .map(|v| VariantPlace {
                variant: v.variant,
                branch: v.branch.clone(),
                worktree_path: v.worktree_path.clone(),
            })
            .collect(),
    }
}

/// A finished variant counts as passing when the verifier said pass; anything that did not
/// finish counts as a failure of that model at that effort.
fn sample_of(r: &captain_core::domains::trials::TrialResultRow) -> Sample {
    Sample {
        model: r.model.clone(),
        effort: r.effort.clone(),
        size: r.size.map(|s| s.as_str().to_owned()),
        passed: r.outcome == TrialOutcome::Finished && r.verdict == Some(VerdictResult::Pass),
        cost_usd: r.cost_usd,
        duration_sec: r.duration_sec,
    }
}

pub struct TrialPicks {
    rt: Arc<Runtime>,
    pub(super) store: Arc<Store>,
    pub(super) worktrees: Arc<Worktrees>,
    pub(super) code: Arc<Code>,
    /// One pick at a time: two at once would race over the same task's worktree.
    picking: tokio::sync::Mutex<()>,
    timers: Mutex<Vec<tokio::task::JoinHandle<()>>>,
}

impl std::fmt::Debug for TrialPicks {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TrialPicks").finish_non_exhaustive()
    }
}

impl TrialPicks {
    #[must_use]
    pub fn new(
        rt: Arc<Runtime>,
        store: Arc<Store>,
        worktrees: Arc<Worktrees>,
        code: Arc<Code>,
    ) -> Arc<Self> {
        Arc::new(Self {
            rt,
            store,
            worktrees,
            code,
            picking: tokio::sync::Mutex::new(()),
            timers: Mutex::new(Vec::new()),
        })
    }

    async fn pick(&self, p: PickIn, call: &Call) -> Result<PickOut, CaptainError> {
        let _held = self.picking.lock().await;
        let full = self.store.query(|c| c.trial_get(&p.trial_id))?;
        if p.reason.trim().is_empty() {
            return Err(validation("say why this variant (reason)"));
        }
        if full.variant(p.variant).is_some_and(|v| v.run_id.is_none()) {
            return Err(validation(format!("variant {} never ran", p.variant)));
        }
        let live = self.store.query(|c| {
            c.run_list(&captain_core::domains::runs::RunListParams {
                task_id: Some(full.trial.task_id.clone()),
                live: Some(true),
                ..Default::default()
            })
        })?;
        if let Some(r) = live.items.first() {
            return Err(CaptainError::new(
                ErrorCode::Conflict,
                format!(
                    "task {} has a live run ({}); a pick would move its worktree under it",
                    full.trial.task_id, r.id
                ),
            ));
        }
        refuse_moved_on(&self.store, &self.worktrees, &full).await?;
        refuse_own_work(&self.store, &self.worktrees, &full, p.variant).await?;
        if call.opts.dry_run {
            // Checks only: nothing moves.
            let trial = self
                .store
                .command(call, |c, ctx| {
                    c.trial_pick(
                        ctx,
                        &PickParams {
                            trial_id: full.trial.id.clone(),
                            variant: p.variant,
                            reason: p.reason.clone(),
                        },
                    )
                })?
                .trial
                .trial;
            return Ok(PickOut {
                trial,
                branch: branch_of(&full.trial.task_id),
            });
        }
        let place = place_of(&full);
        let w = pick::apply(&self.worktrees, &place, p.variant).await?;
        let out = self.store.command(call, |c, ctx| {
            c.trial_pick(
                ctx,
                &PickParams {
                    trial_id: full.trial.id.clone(),
                    variant: p.variant,
                    reason: p.reason.clone(),
                },
            )
        })?;
        pick::clear_others(&self.worktrees, &place, p.variant).await;
        // The pick stands even if the task can't move on; the person is told, not only the log.
        if let Err(e) = carry_on(&self.store, &self.worktrees, &full, p.variant).await {
            tracing::warn!(trial = full.trial.id, error = %e, "the task did not carry on from its pick");
            did_not_carry_on(
                &self.store,
                &full.trial.task_id,
                &full.trial.id,
                p.variant,
                &e,
            );
        }
        Ok(PickOut {
            trial: out.trial.trial,
            branch: w.branch,
        })
    }

    pub(super) async fn rev(&self, repo: &str, branch: &str) -> Option<String> {
        git_ok(
            Path::new(repo),
            &[
                "rev-parse",
                "--verify",
                "--quiet",
                &format!("refs/heads/{branch}^{{commit}}"),
            ],
            &self.worktrees.git_options(Path::new(repo)),
        )
        .await
        .ok()
        .filter(|s| !s.is_empty())
    }

    /// Where a variant's work is now: its own branch and worktree, or the task's once picked.
    pub(super) fn place_of_variant(
        full: &TrialFull,
        n: i64,
    ) -> Result<(String, String), CaptainError> {
        let v = full
            .variant(n)
            .ok_or_else(|| not_found(format!("trial {} has no variant {n}", full.trial.id)))?;
        if full.trial.state == TrialState::Picked && full.trial.picked_variant == Some(n) {
            return Ok((branch_of(&full.trial.task_id), String::new()));
        }
        Ok((v.branch.clone(), v.worktree_path.clone()))
    }

    pub async fn diff(&self, p: DiffIn) -> Result<CodeDiff, CaptainError> {
        let full = self.store.query(|c| c.trial_get(&p.trial_id))?;
        if p.original == Some(true) {
            return self.diff_with_original(&full, &p).await;
        }
        let task = full.trial.task_id.clone();
        let repo = self.worktrees.repo_for(Some(&task)).await?;
        let (branch_a, path_a) = Self::place_of_variant(&full, p.a)?;
        let path_a = if path_a.is_empty() {
            self.worktrees.path_for(&task)
        } else {
            path_a
        };
        let Some(b) = p.b else {
            // One variant against the trial's start, uncommitted work included while it has a
            // worktree.
            if self.worktrees.is_worktree(Path::new(&path_a)).await {
                return self
                    .code
                    .range_diff(
                        &task,
                        &path_a,
                        &full.trial.base_sha,
                        None,
                        p.path.as_deref(),
                        p.max_bytes,
                        None,
                    )
                    .await;
            }
            let Some(head) = self.rev(&repo, &branch_a).await else {
                return Err(not_found(format!(
                    "variant {}'s branch {branch_a} is gone (cleaned up 7 days after the pick)",
                    p.a
                )));
            };
            return self
                .code
                .range_diff(
                    &task,
                    &repo,
                    &full.trial.base_sha,
                    Some(&head),
                    p.path.as_deref(),
                    p.max_bytes,
                    None,
                )
                .await;
        };
        let (branch_b, path_b) = Self::place_of_variant(&full, b)?;
        let path_b = if path_b.is_empty() {
            self.worktrees.path_for(&task)
        } else {
            path_b
        };
        let (Some(ha), Some(hb)) = (
            self.rev(&repo, &branch_a).await,
            self.rev(&repo, &branch_b).await,
        ) else {
            return Err(not_found(format!(
                "variant {} or {b} no longer has a branch (cleaned up 7 days after the pick)",
                p.a
            )));
        };
        // Between two variants only committed work compares; say so when either has more.
        let mut dirty = Vec::new();
        for (n, path) in [(p.a, &path_a), (b, &path_b)] {
            if !self
                .worktrees
                .dirty_files(Path::new(path))
                .await?
                .is_empty()
            {
                dirty.push(n.to_string());
            }
        }
        let note = (!dirty.is_empty()).then(|| {
            format!(
                "variant {} has uncommitted changes not in this diff; diff it alone to see them",
                dirty.join(" and ")
            )
        });
        self.code
            .range_diff(
                &task,
                &repo,
                &ha,
                Some(&hb),
                p.path.as_deref(),
                p.max_bytes,
                note,
            )
            .await
    }

    pub fn stats(&self, p: &StatsIn) -> Result<Stats, CaptainError> {
        let since = p
            .since
            .as_deref()
            .map(|s| since_iso(s, self.rt.clock.now_ms()))
            .transpose()?;
        let rows = self.store.query(|c| {
            c.trial_results(&TrialResultsParams {
                since,
                size: p.size,
                model: p.model.clone(),
            })
        })?;
        Ok(stats::aggregate(
            &rows.iter().map(sample_of).collect::<Vec<_>>(),
        ))
    }

    /// Picked trials whose unpicked branches are past their 7 days.
    pub async fn sweep(&self) -> usize {
        let Ok(picked) = self.store.query(|c| {
            c.trial_list(&TrialListParams {
                task_id: None,
                state: Some(TrialState::Picked),
            })
        }) else {
            return 0;
        };
        let mut all = Vec::new();
        for t in picked {
            let Some(at) = t.picked_at.as_deref().and_then(ms_from_iso) else {
                continue;
            };
            let Ok(repo) = self.worktrees.repo_for(Some(&t.trial.task_id)).await else {
                continue;
            };
            all.push(Unpicked {
                trial_id: t.trial.id.clone(),
                repo,
                picked_at_ms: at,
                branches: t
                    .variants
                    .iter()
                    .filter(|v| Some(v.variant) != t.trial.picked_variant)
                    .map(|v| v.branch.clone())
                    .collect(),
            });
        }
        let due = cleanup::due(all, self.rt.clock.now_ms());
        cleanup::delete_branches(&self.worktrees, &due).await
    }

    fn start_sweeper(self: &Arc<Self>) {
        let me = Arc::downgrade(self);
        let shutdown = self.rt.shutdown.clone();
        let mut advanced = self.rt.clock.advanced();
        let h = tokio::spawn(async move {
            let mut t = tokio::time::interval(SWEEP_EVERY);
            loop {
                tokio::select! {
                    () = shutdown.cancelled() => break,
                    _ = t.tick() => {}
                    r = advanced.changed() => if r.is_err() { break },
                }
                let Some(s) = me.upgrade() else { break };
                let n = s.sweep().await;
                if n > 0 {
                    tracing::info!(deleted = n, "unpicked trial branches deleted");
                }
            }
        });
        self.timers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(h);
    }
}

impl Domain for TrialPicks {
    fn name(&self) -> &'static str {
        "trial_picks"
    }

    fn register(self: Arc<Self>, reg: &mut Registry) -> Result<(), CaptainError> {
        let me = Arc::clone(&self);
        reg.method("trial.pick", move |p: PickIn, call: Call| {
            let me = Arc::clone(&me);
            async move { me.pick(p, &call).await }
        })?;
        let me = Arc::clone(&self);
        reg.method("trial.diff", move |p: DiffIn, _: Call| {
            let me = Arc::clone(&me);
            async move { me.diff(p).await }
        })?;
        reg.sync("trial.stats", move |p: StatsIn, _: &Call| self.stats(&p))
    }

    fn start(self: Arc<Self>) -> BoxFuture<'static, Result<(), CaptainError>> {
        Box::pin(async move {
            self.start_sweeper();
            Ok(())
        })
    }

    fn stop(self: Arc<Self>) -> BoxFuture<'static, ()> {
        Box::pin(async move {
            let timers =
                std::mem::take(&mut *self.timers.lock().unwrap_or_else(PoisonError::into_inner));
            for t in timers {
                t.abort();
            }
        })
    }
}

#[cfg(test)]
mod tests {
    mod keeps_work;

    use captain_core::domains::trials::{
        CreateTrialParams, NewTrialVariant, VariantEndParams, VariantRunParams,
    };
    use captain_core::{RunRole, TrialCommands};
    use serde_json::json;

    use super::*;
    use crate::caller::Caller;
    use crate::domains::git::worktrees::WorktreeDeps;
    use crate::testkit::{
        call, commit_file, create, init_repo, live_run, runtime_at, sh_git, store,
    };

    struct Fx {
        _dir: tempfile::TempDir,
        rt: Arc<Runtime>,
        store: Arc<Store>,
        wt: Arc<Worktrees>,
        picks: Arc<TrialPicks>,
    }

    fn fx() -> Fx {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path().join("ws");
        init_repo(&ws);
        let rt = runtime_at(&dir.path().join("home"));
        let store = store(&rt);
        let wt = Worktrees::new(WorktreeDeps {
            store: Arc::clone(&store),
            workspace: ws,
            worktrees_dir: dir.path().join("home/worktrees"),
            git_env: None,
            on_removed: None,
            integration: None,
        });
        let code = Code::new(Arc::clone(&store), Arc::clone(&wt));
        let picks = TrialPicks::new(Arc::clone(&rt), Arc::clone(&store), Arc::clone(&wt), code);
        Fx {
            _dir: dir,
            rt,
            store,
            wt,
            picks,
        }
    }

    /// A finished two-variant trial: variant 1 passed, variant 2 failed, each with a commit.
    fn trial(f: &Fx) -> TrialFull {
        let t = create(&f.store, json!({"title": "t", "size": "M"}));
        let ws = f.wt.workspace().to_path_buf();
        let base = sh_git(&ws, &["rev-parse", "HEAD"]);
        let mut variants = Vec::new();
        for (k, model) in [(1, "opus"), (2, "sonnet")] {
            let path = format!("{}-try-{k}", f.wt.path_for(&t.id));
            let branch = format!("captain/{}-try-{k}", t.id);
            sh_git(&ws, &["worktree", "add", "-q", "-b", &branch, &path, &base]);
            commit_file(
                Path::new(&path),
                &format!("v{k}.txt"),
                &format!("{model}\n"),
            );
            variants.push(NewTrialVariant {
                model: model.into(),
                effort: Some("high".into()),
                branch,
                worktree_path: path,
            });
        }
        let p = CreateTrialParams {
            task_id: t.id.clone(),
            brief_snapshot: "do it".into(),
            brief_hash: "h".into(),
            base_sha: base,
            budget_usd: 2.0,
            verifier_model: "sonnet".into(),
            variants,
            id: None,
        };
        let id = f
            .store
            .command_as("user", |c, ctx| c.trial_create(ctx, &p))
            .unwrap()
            .trial
            .trial
            .id;
        // The variants' runs as rows only, on a task of their own: a live run on the trial's task
        // would block the pick.
        let elsewhere = create(&f.store, json!({"title": "elsewhere"}));
        for k in [1, 2] {
            let run = live_run(&f.store, Some(&elsewhere.id), RunRole::Worker);
            let rp = VariantRunParams {
                trial_id: id.clone(),
                variant: k,
                run_id: run.id,
            };
            f.store
                .command_as("system", |c, ctx| c.trial_variant_set_run(ctx, &rp))
                .unwrap();
            let ep = VariantEndParams {
                trial_id: id.clone(),
                variant: k,
                outcome: Some(TrialOutcome::Finished),
                commands: Some(TrialCommands::Pass),
                verdict: Some(if k == 1 {
                    VerdictResult::Pass
                } else {
                    VerdictResult::Fail
                }),
                cost_usd: Some(if k == 1 { 0.9 } else { 0.3 }),
                duration_sec: Some(60.0),
                ..VariantEndParams::default()
            };
            f.store
                .command_as("system", |c, ctx| c.trial_variant_end(ctx, &ep))
                .unwrap();
        }
        f.store.query(|c| c.trial_get(&id)).unwrap()
    }

    #[tokio::test]
    async fn pick_diff_stats_and_the_seven_day_sweep() {
        let f = fx();
        let full = trial(&f);
        assert_eq!(full.trial.state, TrialState::Done);
        let task = full.trial.task_id.clone();
        let user = call(&f.rt, Caller::user());

        // Two variants side by side, then one against the start.
        let d = f
            .picks
            .diff(DiffIn {
                trial_id: full.trial.id.clone(),
                a: 1,
                b: Some(2),
                path: Some("v2.txt".into()),
                ..DiffIn::default()
            })
            .await
            .unwrap();
        let names: Vec<&str> = d.files.iter().map(|x| x.path.as_str()).collect();
        assert_eq!(names, ["v1.txt", "v2.txt"]);
        assert!(d.patch.unwrap().contains("+sonnet"));
        let d = f
            .picks
            .diff(DiffIn {
                trial_id: full.trial.id.clone(),
                a: 2,
                b: None,
                path: None,
                ..DiffIn::default()
            })
            .await
            .unwrap();
        assert_eq!(d.files.len(), 1);

        let st = f
            .picks
            .stats(&StatsIn {
                size: None,
                since: Some("30d".into()),
                model: None,
            })
            .unwrap();
        assert_eq!(st.groups.len(), 2);
        assert!(st.groups.iter().all(|g| g.low_sample));

        let out = f
            .picks
            .pick(
                PickIn {
                    trial_id: full.trial.id.clone(),
                    variant: 1,
                    reason: "passed".into(),
                },
                &user,
            )
            .await
            .unwrap();
        assert_eq!(out.branch, format!("captain/{task}"));
        assert_eq!(out.trial.state, TrialState::Picked);
        assert!(Path::new(&f.wt.path_for(&task)).join("v1.txt").exists());
        assert!(
            !Path::new(&full.variants[1].worktree_path).exists(),
            "unpicked worktree goes now"
        );
        let ws = f.wt.workspace().to_path_buf();
        assert!(
            f.wt.branch_exists(&ws, &full.variants[1].branch).await,
            "its branch stays 7 days"
        );
        // The picked variant is diffed where it now lives.
        let d = f
            .picks
            .diff(DiffIn {
                trial_id: full.trial.id.clone(),
                a: 1,
                b: Some(2),
                path: None,
                ..DiffIn::default()
            })
            .await
            .unwrap();
        assert_eq!(d.files.len(), 2);
        // Without a path the whole comparison comes back, as `git diff` would print it.
        let patch = d.patch.unwrap_or_default();
        assert!(
            patch.contains("-opus\ndiff --git") && patch.contains("+sonnet"),
            "{patch}"
        );

        carried_on(&f, &full);
        let out = repicked_a_failure(&f, &full, &user).await;

        assert_eq!(f.picks.sweep().await, 0);
        f.rt.clock.advance(cleanup::KEEP_UNPICKED_MS + 1000);
        assert_eq!(f.picks.sweep().await, 1);
        assert!(!f.wt.branch_exists(&ws, &full.variants[1].branch).await);
        assert!(f.wt.branch_exists(&ws, &out.branch).await);
        let gone = DiffIn {
            trial_id: full.trial.id.clone(),
            a: 2,
            b: None,
            path: None,
            ..DiffIn::default()
        };
        let e = f.picks.diff(gone).await.unwrap_err();
        assert_eq!(e.body.code, ErrorCode::NotFound);
    }

    /// The task carries on from the pick: variant 1 passed, so the task is done.
    fn carried_on(f: &Fx, full: &TrialFull) {
        let id = &full.trial.task_id;
        let task = f.store.query(|c| c.task_get(id)).unwrap().task.task;
        assert_eq!(task.picked_run_id, full.variants[0].run_id);
        assert_eq!(task.intent, captain_core::TaskIntent::Done);
        let commits = f.store.query(|c| c.task_commits(id)).unwrap();
        assert_eq!(commits.len(), 1);
        let verdicts = f.store.query(|c| c.verdict_list(id)).unwrap();
        assert_eq!(
            verdicts.first().map(|v| v.result),
            Some(VerdictResult::Pass)
        );
    }

    /// Re-picking variant 2, which failed its verification, takes the pass back: the task is
    /// todo again, its newest verdict is the failure, and only variant 2's commits are its own.
    /// Then back to variant 1.
    async fn repicked_a_failure(f: &Fx, full: &TrialFull, user: &Call) -> PickOut {
        let id = &full.trial.task_id;
        let p = PickIn {
            trial_id: full.trial.id.clone(),
            variant: 2,
            reason: "try the other".into(),
        };
        f.picks.pick(p, user).await.unwrap();
        let task = f.store.query(|c| c.task_get(id)).unwrap().task.task;
        assert_eq!(task.picked_run_id, full.variants[1].run_id);
        assert_eq!(task.intent, captain_core::TaskIntent::Todo);
        let commits = f.store.query(|c| c.task_commits(id)).unwrap();
        assert_eq!(commits.len(), 1);
        assert_eq!(commits[0].run_id, full.variants[1].run_id);
        let verdicts = f.store.query(|c| c.verdict_list(id)).unwrap();
        assert_eq!(
            verdicts.first().map(|v| v.result),
            Some(VerdictResult::Fail)
        );
        let p = PickIn {
            trial_id: full.trial.id.clone(),
            variant: 1,
            reason: "back to the one that passed".into(),
        };
        f.picks.pick(p, user).await.unwrap()
    }

    #[tokio::test]
    async fn pick_waits_for_the_trial_and_for_live_runs() {
        let f = fx();
        let full = trial(&f);
        let user = call(&f.rt, Caller::user());
        let run = live_run(&f.store, Some(&full.trial.task_id), RunRole::Worker);
        let e = f
            .picks
            .pick(
                PickIn {
                    trial_id: full.trial.id.clone(),
                    variant: 2,
                    reason: "x".into(),
                },
                &user,
            )
            .await
            .unwrap_err();
        assert_eq!(e.body.code, ErrorCode::Conflict);
        assert!(e.body.message.contains(&run.id));
        assert!(
            Path::new(&full.variants[0].worktree_path).exists(),
            "nothing moved"
        );
    }

    #[test]
    fn since_reads_durations_and_times() {
        let now = ms_from_iso("2026-12-19T00:00:00Z").unwrap();
        assert_eq!(since_iso("30d", now).unwrap(), "2026-11-19T00:00:00.000Z");
        assert_eq!(since_iso("1w", now).unwrap(), "2026-12-12T00:00:00.000Z");
        assert_eq!(since_iso("12h", now).unwrap(), "2026-12-18T12:00:00.000Z");
        assert_eq!(
            since_iso("2026-12-01T00:00:00Z", now).unwrap(),
            "2026-12-01T00:00:00Z"
        );
        assert!(since_iso("lately", now).is_err());
    }
}
