//! After `trial.pick` the task carries on from the picked variant (§21.2): its commits and run
//! are the task's, and a variant that passed the trial's verification (the same commands and
//! verifier as `task.verify`) is the task's pass, so the task is done and the normal flow (merge
//! into the parent, draft PR for a tree) takes it from there. A variant that did not pass leaves
//! the task to be worked on from its branch.

use std::path::Path;

use captain_core::domains::tasks::{ApproveParams, LogParams, TaskPatch, UpdateParams};
use captain_core::domains::trials::TrialFull;
use captain_core::domains::verdicts::RecordVerdictParams;
use captain_core::domains::worktrees::DropCommitsParams;
use captain_core::{
    AskKind, CreateAskParams, ReadEventsParams, Task, TaskIntent, TaskPhase, TrialCommands,
    TrialState, VerdictResult, VerdictStage,
};
use captain_protocol::{CaptainError, ErrorCode};

use super::baseline::original;
use crate::domains::git::worktrees::HEADS;
use crate::domains::git::{Worktrees, git_ok};
use crate::domains::verify::reworded_since;
use crate::run_control::short_id;
use crate::store::Store;

/// A pick can be changed only while the picked branch is still the task's own: once it was merged
/// into the parent or pushed for a PR, that work has left and a swap would not reach it.
pub async fn refuse_moved_on(
    store: &Store,
    worktrees: &Worktrees,
    full: &TrialFull,
) -> Result<(), CaptainError> {
    if full.trial.state != TrialState::Picked {
        return Ok(());
    }
    let Some(rec) = store.query(|c| c.worktree_for_task(&full.trial.task_id))? else {
        return Ok(());
    };
    let moved = |what: &str| {
        CaptainError::new(
            ErrorCode::Conflict,
            format!(
                "{} was already {what}; the pick can no longer change",
                rec.branch
            ),
        )
        .with_hint("start a new trial, or reopen the task and work from its branch")
    };
    if rec.merged_sha.is_some() {
        return Err(moved("merged"));
    }
    let repo = Path::new(&rec.repo);
    let opts = worktrees.git_options(repo);
    let theirs = worktrees.remote_ref(repo, &rec.branch).await;
    let pushed = git_ok(
        repo,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("{theirs}^{{commit}}"),
        ],
        &opts,
    )
    .await
    .is_ok();
    if pushed {
        return Err(moved("pushed to origin"));
    }
    // Whatever recorded it or not (Mac mini 12/19: a local landing wrote no merge): the picked
    // work is on another branch once another branch holds its tip. The trial's start is on main
    // by definition, so a variant with no commits of its own says nothing.
    let Ok(tip) = git_ok(
        repo,
        &["rev-parse", "--verify", "--quiet", &rec.branch],
        &opts,
    )
    .await
    else {
        return Ok(());
    };
    let tip = tip.trim().to_owned();
    if tip == full.trial.base_sha {
        return Ok(());
    }
    let holders = git_ok(
        repo,
        &[
            "for-each-ref",
            "--contains",
            &tip,
            "--format=%(refname)",
            "refs/heads",
            "refs/remotes",
        ],
        &opts,
    )
    .await
    .unwrap_or_default();
    let own = format!("refs/heads/{}", rec.branch);
    let variants = HEADS.map(|ours| format!("{ours}{}-try-", full.trial.task_id));
    if let Some(other) = holders
        .lines()
        .map(str::trim)
        .find(|r| !r.is_empty() && *r != own && !variants.iter().any(|v| r.starts_with(v)))
    {
        let other = other
            .strip_prefix("refs/heads/")
            .or_else(|| other.strip_prefix("refs/"))
            .unwrap_or(other);
        return Err(moved(&format!("merged into {other}")));
    }
    Ok(())
}

/// A trial of a task that already has its own work (most trials run on finished tasks, to compare
/// models) has nothing to pick: that work would be replaced. Said here in words the person can act
/// on; the clients offer no pick when `trial.show` has a `baseline`, which is the same work.
pub async fn refuse_own_work(
    store: &Store,
    worktrees: &Worktrees,
    full: &TrialFull,
    k: i64,
) -> Result<(), CaptainError> {
    let (Some(_), Some(row)) = (original(store, worktrees, full).await, full.variant(k)) else {
        return Ok(());
    };
    // A pick that went through in git but was not recorded: the task's work is the variant's.
    if worktrees
        .is_half_adopted(&full.trial.task_id, &row.branch)
        .await?
    {
        return Ok(());
    }
    let merged = store
        .query(|c| c.worktree_for_task(&full.trial.task_id))?
        .is_some_and(|r| r.merged_sha.is_some());
    let state = if merged {
        "is already merged"
    } else {
        "has work of its own"
    };
    Err(CaptainError::new(
        ErrorCode::Conflict,
        format!(
            "task {} {state}, so no variant can be picked in its place: this trial only compares",
            short_id(&full.trial.task_id)
        ),
    )
    .with_hint(format!(
        "to use variant {k}'s work, start a new task and tell its worker to merge {}",
        row.branch
    )))
}

/// The task's criteria or brief changed after the trial froze them: its verdicts are about a text
/// nobody wants any more (exploratory P27, 12/22: work without the LICENSE file the task now asked
/// for was done and on main).
fn reworded(store: &Store, full: &TrialFull) -> Result<bool, CaptainError> {
    store.query(|c| {
        // A trial's events are its task's.
        let events = c.read_events(&ReadEventsParams {
            since: 0,
            limit: Some(10_000),
            entity: Some("task".into()),
            entity_id: Some(full.trial.task_id.clone()),
            ..ReadEventsParams::default()
        })?;
        let started = events.iter().find(|e| {
            e.kind == "trial.started"
                && e.payload.get("trialId").and_then(|i| i.as_str()) == Some(&full.trial.id)
        });
        match started {
            Some(e) => reworded_since(c, &full.trial.task_id, e.seq),
            None => Ok(false),
        }
    })
}

/// Puts the picked work up for a check against what the task says now, whatever the trial made of
/// it. The caller starts that check; should the daemon stop first, the next one does.
fn to_be_checked(store: &Store, task_id: &str, k: i64) -> Result<TaskIntent, CaptainError> {
    let p = LogParams {
        id: task_id.to_owned(),
        kind: "note".into(),
        text: format!(
            "The task's criteria or brief changed after the trial began, so the trial's result for variant {k} does not count; the picked work is verified again."
        ),
    };
    store.command_as("system", |c, ctx| c.task_log(ctx, &p))?;
    out_of_draft(store, task_id)?;
    let task = store.query(|c| c.task_get(task_id))?.task.task;
    set_intent(store, &task, TaskIntent::Verify)?;
    Ok(TaskIntent::Verify)
}

fn set_intent(store: &Store, task: &Task, intent: TaskIntent) -> Result<(), CaptainError> {
    if task.intent == intent {
        return Ok(());
    }
    let p = UpdateParams {
        id: task.id.clone(),
        expect_version: task.version,
        patch: TaskPatch {
            intent: Some(intent),
            ..TaskPatch::default()
        },
    };
    store.command_as("system", |c, ctx| c.task_update(ctx, &p))?;
    Ok(())
}

/// What the task became after the pick: its intent then, for the reply and the log. `Verify` asks
/// the caller to start a check.
pub async fn carry_on(
    store: &Store,
    worktrees: &Worktrees,
    full: &TrialFull,
    k: i64,
) -> Result<TaskIntent, CaptainError> {
    let task_id = full.trial.task_id.as_str();
    let task = store.query(|c| c.task_get(task_id))?.task.task;
    let Some(row) = full.variant(k) else {
        return Ok(task.intent);
    };
    let repick = full.trial.state == TrialState::Picked;
    if repick {
        // The earlier pick's commits left with its branch.
        let p = DropCommitsParams {
            task_id: task_id.to_owned(),
        };
        store.command_as("system", |c, ctx| c.task_commits_dropped(ctx, &p))?;
    }
    worktrees
        .scan_commits(task_id, row.run_id.as_deref())
        .await?;
    if task.intent != TaskIntent::Cancelled && reworded(store, full)? {
        return to_be_checked(store, task_id, k);
    }
    let passed =
        row.verdict == Some(VerdictResult::Pass) && row.commands != Some(TrialCommands::Fail);
    let intent = if passed {
        let effort = row
            .effort
            .as_deref()
            .map(|e| format!(":{e}"))
            .unwrap_or_default();
        let v = RecordVerdictParams {
            task_id: task_id.to_owned(),
            run_id: row.run_id.clone(),
            verifier_run_id: None,
            stage: VerdictStage::Verifier,
            result: VerdictResult::Pass,
            passed: row.passed,
            total: row.total,
            summary: format!(
                "Trial {} variant {k} ({}{effort}), picked: {}",
                full.trial.id,
                row.model,
                row.verdict_summary.as_deref().unwrap_or("passed")
            ),
        };
        store.command_as("system", |c, ctx| c.verdict_record(ctx, &v))?;
        TaskIntent::Done
    } else {
        // A variant that did not pass is the task's newest verdict too, so the task's record says
        // where its work stands, and nothing ships on an earlier pick's pass (re-pick); a done
        // task reopens.
        let v = RecordVerdictParams {
            task_id: task_id.to_owned(),
            run_id: row.run_id.clone(),
            verifier_run_id: None,
            stage: VerdictStage::Verifier,
            result: match row.verdict {
                Some(VerdictResult::Pass) | None => VerdictResult::Fail,
                Some(r) => r,
            },
            passed: row.passed,
            total: row.total,
            summary: format!(
                "Trial {} variant {k} ({}), picked, did not pass: {}",
                full.trial.id,
                row.model,
                row.verdict_summary.as_deref().unwrap_or("no verdict")
            ),
        };
        store.command_as("system", |c, ctx| c.verdict_record(ctx, &v))?;
        TaskIntent::Todo
    };
    if matches!(task.intent, TaskIntent::Cancelled) {
        return Ok(task.intent);
    }
    if task.intent == intent {
        if intent == TaskIntent::Done {
            out_of_draft(store, task_id)?;
        }
        return Ok(task.intent);
    }
    if intent == TaskIntent::Todo && task.intent != TaskIntent::Done {
        return Ok(task.intent);
    }
    set_intent(store, &task, intent)?;
    if intent == TaskIntent::Done {
        out_of_draft(store, task_id)?;
    }
    Ok(intent)
}

/// A picked pass is the person's decision on the work, so a draft task it finishes is no plan
/// any more: approved, or it shows as a draft though done (desktop acceptance 12/20, line E).
/// A task inside a draft tree stays the tree's: that plan is approved as a whole.
fn out_of_draft(store: &Store, task_id: &str) -> Result<(), CaptainError> {
    let task = store.query(|c| c.task_get(task_id))?.task.task;
    if task.phase != TaskPhase::Draft {
        return Ok(());
    }
    if let Some(parent) = task.parent_id.as_deref()
        && store.query(|c| c.task_get(parent))?.task.task.phase == TaskPhase::Draft
    {
        return Ok(());
    }
    let p = ApproveParams {
        id: task.id.clone(),
        expect_version: task.version,
        seen: None,
    };
    store.command_as("system", |c, ctx| c.plan_approve(ctx, &p))?;
    Ok(())
}

/// The pick stood but the task did not move on from it (12/20: only a log line said so, and the
/// task sat as it was). A card in Needs you says what is left to do by hand.
pub fn did_not_carry_on(store: &Store, task_id: &str, trial_id: &str, k: i64, err: &CaptainError) {
    let task = short_id(task_id);
    let body = format!(
        "Trial {} variant {k} was picked, but task {task} did not carry on from it: {}. Its branch holds the picked work; check the task (capi task get {task}) and set its intent yourself, or pick again.",
        short_id(trial_id),
        err.body.message
    );
    tell(store, task_id, body);
}

/// Captain stopped in the middle of a pick and the next one could not finish it.
pub fn pick_cut_off(store: &Store, task_id: &str, trial_id: &str, k: i64, err: &CaptainError) {
    let body = format!(
        "Captain stopped while variant {k} of trial {} was being picked, and could not finish it now: {}. Nothing was deleted. Pick it again in the trial of task {}.",
        short_id(trial_id),
        err.body.message,
        short_id(task_id)
    );
    tell(store, task_id, body);
}

fn tell(store: &Store, task_id: &str, body: String) {
    let p = CreateAskParams {
        body,
        task_id: Some(task_id.to_owned()),
        kind: Some(AskKind::Stuck),
        route_to: Some("user".into()),
        ..CreateAskParams::default()
    };
    if let Err(e) = store.command_as("system", |c, ctx| c.ask_create(ctx, &p)) {
        tracing::warn!(error = %e, "could not tell the person about a pick");
    }
}

#[cfg(test)]
mod tests {
    use captain_core::AskListParams;
    use serde_json::json;

    use super::*;
    use crate::testkit;

    #[test]
    fn a_failed_carry_on_reaches_the_person() {
        let rt = testkit::runtime();
        let store = testkit::store(&rt);
        let task = testkit::create(&store, json!({ "title": "Reverse" }));
        let err = CaptainError::new(ErrorCode::Conflict, "version moved");
        did_not_carry_on(&store, &task.id, "tr_01abcdef", 2, &err);
        let asks = store
            .query(|c| {
                c.ask_list(&AskListParams {
                    route_to: Some("user".into()),
                    ..AskListParams::default()
                })
            })
            .map(|p| p.items)
            .unwrap_or_default();
        assert_eq!(asks.len(), 1);
        assert_eq!(asks[0].kind, AskKind::Stuck);
        assert_eq!(asks[0].task_id.as_deref(), Some(task.id.as_str()));
        assert!(asks[0].body.contains("variant 2 was picked"));
        assert!(asks[0].body.contains("version moved"));
    }
}
