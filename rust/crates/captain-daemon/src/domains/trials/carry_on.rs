//! After `trial.pick` the task carries on from the picked variant (§21.2): its commits and run
//! are the task's, and a variant that passed the trial's verification (the same commands and
//! verifier as `task.verify`) is the task's pass, so the task is done and the normal flow (merge
//! into the parent, draft PR for a tree) takes it from there. A variant that did not pass leaves
//! the task to be worked on from its branch.

use std::path::Path;

use captain_core::domains::tasks::{TaskPatch, UpdateParams};
use captain_core::domains::trials::TrialFull;
use captain_core::domains::verdicts::RecordVerdictParams;
use captain_core::domains::worktrees::DropCommitsParams;
use captain_core::{TaskIntent, TrialCommands, TrialState, VerdictResult, VerdictStage};
use captain_protocol::{CaptainError, ErrorCode};

use crate::domains::git::{Worktrees, git_ok};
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
        return Err(moved("merged into its parent"));
    }
    let repo = Path::new(&rec.repo);
    let pushed = git_ok(
        repo,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("refs/remotes/origin/{}^{{commit}}", rec.branch),
        ],
        &worktrees.git_options(repo),
    )
    .await
    .is_ok();
    if pushed {
        return Err(moved("pushed to origin"));
    }
    Ok(())
}

/// What the task became after the pick: its intent then, for the reply and the log.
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
        // A re-pick of a variant that did not pass undoes an earlier pick's pass: its verdict
        // becomes the task's newest, so nothing ships on the old one, and a done task reopens.
        if repick {
            let v = RecordVerdictParams {
                task_id: task_id.to_owned(),
                run_id: row.run_id.clone(),
                verifier_run_id: None,
                stage: VerdictStage::Verifier,
                result: row.verdict.unwrap_or(VerdictResult::Fail),
                passed: row.passed,
                total: row.total,
                summary: format!(
                    "Trial {} variant {k} ({}), re-picked, did not pass: {}",
                    full.trial.id,
                    row.model,
                    row.verdict_summary.as_deref().unwrap_or("no verdict")
                ),
            };
            store.command_as("system", |c, ctx| c.verdict_record(ctx, &v))?;
        }
        TaskIntent::Todo
    };
    if matches!(task.intent, TaskIntent::Cancelled) || task.intent == intent {
        return Ok(task.intent);
    }
    if intent == TaskIntent::Todo && task.intent != TaskIntent::Done {
        return Ok(task.intent);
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
    Ok(intent)
}
