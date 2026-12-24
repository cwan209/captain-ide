//! The D2 half of trials as a domain: `trial.pick`, `trial.diff`, `trial.stats`, and the hourly
//! sweep that deletes unpicked branches 7 days after a pick (§21.3, §21.5, §21.6).

use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::Duration;

use captain_core::domains::trials::{Trial, TrialFull, TrialListParams, TrialResultsParams};
use captain_core::{Size, TrialOutcome, TrialState, VerdictResult};
use captain_protocol::{CaptainError, ErrorCode};
use serde::{Deserialize, Serialize};

use super::cleanup::{self, Unpicked};
use super::pick::{TrialPlace, VariantPlace};
use super::picking::SavedPick;
use super::stats::{self, Sample, Stats};
use crate::clock::{iso_from_ms, ms_from_iso, parse_duration};
use crate::domain::{BoxFuture, Call, Domain, Registry};
use crate::domains::code::Code;
use crate::domains::code::service::CodeDiff;
use crate::domains::git::{Worktrees, git_ok};
use crate::domains::verify::Verify;
use crate::domains::verify::in_flight::InFlightFile;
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
pub(super) struct PickOut {
    pub trial: Trial,
    pub branch: String,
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

pub(super) fn validation(msg: impl Into<String>) -> CaptainError {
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

pub(super) fn place_of(full: &TrialFull) -> TrialPlace {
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
/// finish counts as a failure of that model at that effort. One that finished and was judged by
/// nobody says nothing about its model.
fn sample_of(r: &captain_core::domains::trials::TrialResultRow) -> Option<Sample> {
    if r.outcome == TrialOutcome::Finished && r.verdict.is_none() {
        return None;
    }
    Some(Sample {
        model: r.model.clone(),
        effort: r.effort.clone(),
        size: r.size.map(|s| s.as_str().to_owned()),
        passed: r.outcome == TrialOutcome::Finished && r.verdict == Some(VerdictResult::Pass),
        cost_usd: r.cost_usd,
        duration_sec: r.duration_sec,
    })
}

pub struct TrialPicks {
    pub(super) rt: Arc<Runtime>,
    pub(super) store: Arc<Store>,
    pub(super) worktrees: Arc<Worktrees>,
    pub(super) code: Arc<Code>,
    /// One pick at a time: two at once would race over the same task's worktree.
    pub(super) picking: tokio::sync::Mutex<()>,
    pub(super) saved: InFlightFile<SavedPick>,
    pub(super) verify: OnceLock<Arc<Verify>>,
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
        let saved = InFlightFile::named(&rt.config.home, "pick-in-flight.json");
        Arc::new(Self {
            rt,
            store,
            worktrees,
            code,
            picking: tokio::sync::Mutex::new(()),
            saved,
            verify: OnceLock::new(),
            timers: Mutex::new(Vec::new()),
        })
    }

    async fn pick(&self, p: PickIn, call: &Call) -> Result<PickOut, CaptainError> {
        let _held = self.picking.lock().await;
        let full = self.store.query(|c| c.trial_get(&p.trial_id))?;
        if p.reason.trim().is_empty() {
            return Err(validation("say why this variant (reason)"));
        }
        self.check(&full, p.variant).await?;
        let pick = SavedPick {
            trial_id: full.trial.id.clone(),
            variant: p.variant,
            reason: p.reason,
            actor: call.caller.actor.clone(),
        };
        if call.opts.dry_run {
            // Checks only: nothing moves.
            let trial = self
                .store
                .command(call, |c, ctx| c.trial_pick(ctx, &pick.params()))?
                .trial
                .trial;
            return Ok(PickOut {
                trial,
                branch: self.worktrees.branch_of(&full.trial.task_id),
            });
        }
        // A pick refused on the way is over too: the person decides again, not the next daemon.
        self.saved.set(&full.trial.task_id, pick.clone());
        let out = self.go(&full, &pick, Some(call)).await;
        self.over(&full.trial.task_id);
        out
    }

    /// Checks picked work again when the task changed under the trial.
    pub fn plug_verify(&self, verify: Arc<Verify>) {
        let _ = self.verify.set(verify);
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
        &self,
        full: &TrialFull,
        n: i64,
    ) -> Result<(String, String), CaptainError> {
        let v = full
            .variant(n)
            .ok_or_else(|| not_found(format!("trial {} has no variant {n}", full.trial.id)))?;
        if full.trial.state == TrialState::Picked && full.trial.picked_variant == Some(n) {
            return Ok((self.worktrees.branch_of(&full.trial.task_id), String::new()));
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
        let (branch_a, path_a) = self.place_of_variant(&full, p.a)?;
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
        let (branch_b, path_b) = self.place_of_variant(&full, b)?;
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
            &rows.iter().filter_map(sample_of).collect::<Vec<_>>(),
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
            self.finish_cut_off().await;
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
mod tests;
