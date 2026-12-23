//! "Captain could not start" asks: told once per failure, and what keeps a task that can never
//! start from being retried on every daemon restart.

use captain_core::domains::asks::DismissParams;
use captain_core::{Ask, AskKind, AskListParams, AskState, Core, CreateAskParams};
use captain_protocol::{AskReason, CaptainError};

use crate::run_control::{cut_off, stopped_early};
use crate::store::Store;

/// Every ask this module raises starts so: how one from before 1.50.0 is known.
const LEAD: &str = "Captain could not start";

fn start_failures(c: &Core, task_id: &str) -> Result<Vec<Ask>, CaptainError> {
    Ok(c.ask_list(&AskListParams {
        task_id: Some(task_id.to_owned()),
        state: Some(AskState::Open),
        limit: Some(200),
        ..AskListParams::default()
    })?
    .items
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
    let open = store.query(|c| start_failures(c, task_id))?;
    if open.iter().any(|a| a.created_at.as_str() >= updated_at) {
        return Ok(());
    }
    // An ask from before the task last changed describes an earlier attempt; replace it, so that
    // its date says the failure is current (start_blocked).
    for a in open {
        let p = DismissParams {
            id: a.id,
            reason: Some("failed again".into()),
        };
        store.command_as("system", |c, ctx| c.ask_dismiss(ctx, &p))?;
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
    let p = CreateAskParams {
        body: format!(
            "{LEAD} {what}\"{title}\": {}.{hint} Fix it and change the task (or start it by hand); Captain tries again only then, or after a daemon restart.",
            err.body.message
        ),
        task_id: Some(task_id.to_owned()),
        kind: Some(AskKind::Stuck),
        reason: Some(AskReason::StartFailed),
        route_to: Some("user".into()),
        ..CreateAskParams::default()
    };
    store.command_as("system", |c, ctx| c.ask_create(ctx, &p))?;
    Ok(())
}

/// The task failed to start and nobody changed it since: its open start-failure ask is newer than
/// its last change. The scheduler's own memory of failures is lost on restart, so without this a
/// task that can never start (no repository on Luke's install, 12/17) was tried again on every
/// daemon restart, for good.
pub fn start_blocked(c: &Core, task_id: &str, updated_at: &str) -> Result<bool, CaptainError> {
    Ok(start_failures(c, task_id)?
        .iter()
        .any(|a| a.created_at.as_str() >= updated_at))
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
