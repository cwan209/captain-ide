//! "Captain could not start" asks: told once per failure, and what keeps a task that cannot
//! start from being retried before somebody changed it or restarted the daemon.

use captain_core::domains::asks::DismissParams;
use captain_core::{Ask, AskKind, AskListParams, AskState, Core, CreateAskParams};
use captain_protocol::{AskReason, CaptainError};

use crate::run_control::{cut_off, stopped_early};
use crate::store::Store;

/// Every ask this module raises starts so: how one from before 1.50.0 is known.
const LEAD: &str = "Quoll could not start";

fn start_failures(c: &Core, task_id: &str) -> Result<Vec<Ask>, CaptainError> {
    Ok(c.ask_all(&AskListParams {
        task_id: Some(task_id.to_owned()),
        state: Some(AskState::Open),
        ..AskListParams::default()
    })?
    .into_iter()
    .filter(|a| a.is_card(AskReason::StartFailed, LEAD))
    .collect())
}

/// Tell the person a task could not start, once. The scheduler forgets its failures when the
/// daemon restarts and tries again; without this check every restart added another copy of the
/// same ask (Luke's install, 12/17: 9 asks after 3 restarts).
pub fn raise_start_failure(
    store: &Store,
    task_id: &str,
    title: &str,
    updated_at: &str,
    what: &str,
    err: &CaptainError,
) -> Result<(), CaptainError> {
    if stopped_early(err) || cut_off(err) {
        return Ok(());
    }
    // The hint is how to fix it (`capi task set … --repo …`); the ask is where the person reads it.
    let hint = err
        .body
        .hint
        .as_ref()
        .map_or_else(String::new, |h| format!(" Fix: {h}."));
    let what = if what.is_empty() {
        String::new()
    } else {
        format!("{what} ")
    };
    let body = format!(
        "{LEAD} {what}\"{title}\": {}.{hint} Fix it and change the task (or start it by hand); Quoll tries again only then, or after a daemon restart.",
        err.body.message
    );
    let open = store.query(|c| start_failures(c, task_id))?;
    if open
        .iter()
        .any(|a| a.created_at.as_str() >= updated_at && a.text() == body)
    {
        return Ok(());
    }
    // An ask from before the task last changed, or before a restart after which something else is
    // in the way, describes an earlier attempt: this one replaces it.
    for a in open {
        let p = DismissParams {
            id: a.id,
            reason: Some("failed again".into()),
        };
        store.command_as("system", |c, ctx| c.ask_dismiss(ctx, &p))?;
    }
    let p = CreateAskParams {
        body,
        task_id: Some(task_id.to_owned()),
        kind: Some(AskKind::Stuck),
        reason: Some(AskReason::StartFailed),
        route_to: Some("user".into()),
        ..CreateAskParams::default()
    };
    store.command_as("system", |c, ctx| c.ask_create(ctx, &p))?;
    Ok(())
}

/// When the task or one it is part of last changed. A subtask works in the repository of the whole
/// tree and with a model from above it: the card says to set the main task right, and the subtask,
/// itself unchanged, then waited for a restart (12/24).
pub fn changed_at(c: &Core, task_id: &str) -> Result<String, CaptainError> {
    let mut task = c.task_get(task_id)?.task.task;
    let mut newest = task.updated_at;
    while let Some(id) = task.parent_id {
        task = c.task_get(&id)?.task.task;
        newest = newest.max(task.updated_at);
    }
    Ok(newest)
}

/// The task failed to start and nobody changed it since, `updated_at`: its open start-failure ask
/// is newer. Not one from before this daemon, `started_at`: the ask says that a restart
/// tries again, and what was in the way often lies outside the task (LD73, 12/24). One that fails
/// the same way leaves the ask as it is.
pub fn start_blocked(
    c: &Core,
    task_id: &str,
    updated_at: &str,
    started_at: &str,
) -> Result<bool, CaptainError> {
    let since = updated_at.max(started_at);
    Ok(start_failures(c, task_id)?
        .iter()
        .any(|a| a.created_at.as_str() >= since))
}

/// It started after all (fixed, or a restart retried it): its old start-failure ask is moot.
pub fn clear_start_failure(store: &Store, task_id: &str) -> Result<(), CaptainError> {
    for a in store.query(|c| start_failures(c, task_id))? {
        let p = DismissParams {
            id: a.id,
            reason: Some("started".into()),
        };
        store.command_as("system", |c, ctx| c.ask_dismiss(ctx, &p))?;
    }
    Ok(())
}
