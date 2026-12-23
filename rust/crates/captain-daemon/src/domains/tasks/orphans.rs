//! Files on disk no task or run accounts for: found, reported and removed.

use std::path::Path;

use captain_core::{AskListParams, AskState, CreateAskParams};
use captain_protocol::{AskReason, CaptainError};
use serde::Deserialize;
use serde_json::{Value, json};

use super::Tasks;
use crate::domains::cleanup;

#[derive(Debug, Deserialize)]
pub struct PathsParam {
    pub paths: Vec<String>,
}

pub(super) const ORPHAN_ASK: &str = "Captain found files no task or run accounts for";

impl Tasks {
    pub fn orphans(&self) -> Result<Value, CaptainError> {
        Ok(json!({
            "runDirs": cleanup::orphan_run_dirs(&self.store, &self.rt.config.runs_dir),
            "worktrees": self.worktrees.orphans()?,
        }))
    }

    pub async fn remove_orphans(&self, paths: Vec<String>) -> Result<Value, CaptainError> {
        let mut removed = Vec::new();
        let mut skipped = Vec::new();
        for path in paths {
            let p = Path::new(&path);
            let ok = cleanup::remove_orphan_run_dir(&self.store, &self.rt.config.runs_dir, p)
                || self.worktrees.remove_orphan(p).await?;
            if ok {
                removed.push(path);
            } else {
                skipped.push(path);
            }
        }
        Ok(json!({ "removed": removed, "skipped": skipped }))
    }

    /// Startup after recovery: the cleanup jobs a crash left pending (§5.9 step 3), then the
    /// orphan scan (step 4), which lists and asks but never deletes.
    pub async fn run_pending_cleanups(&self) -> Result<(), CaptainError> {
        cleanup::run_cleanups(&self.store, &self.worktrees, &self.rt.config.runs_dir, None).await?;
        self.report_orphans()
    }

    /// One open ask at a time says what was found; the person removes what they confirm with
    /// `capi orphans remove`.
    pub fn report_orphans(&self) -> Result<(), CaptainError> {
        let mut all = cleanup::orphan_run_dirs(&self.store, &self.rt.config.runs_dir);
        all.extend(self.worktrees.orphans()?);
        if all.is_empty() {
            return Ok(());
        }
        tracing::warn!(orphans = ?all, "orphans found");
        let open = self.store.query(|c| {
            c.ask_list(&AskListParams {
                state: Some(AskState::Open),
                limit: Some(1000),
                ..AskListParams::default()
            })
        })?;
        if open
            .items
            .iter()
            .any(|a| a.is_card(AskReason::OrphanFiles, ORPHAN_ASK))
        {
            return Ok(());
        }
        let mut shown: Vec<String> = all.iter().take(20).map(|p| format!("- {p}")).collect();
        if all.len() > 20 {
            shown.push(format!("- … and {} more", all.len() - 20));
        }
        let p = CreateAskParams {
            reason: Some(AskReason::OrphanFiles),
            options: Vec::new(),
            body: format!(
                "{ORPHAN_ASK} ({}):\n{}\n\nNothing was deleted. Check them, then `capi orphans list` and `capi orphans remove --params '{{\"paths\":[…]}}' --yes` for the ones to go.",
                all.len(),
                shown.join("\n")
            ),
            task_id: None,
            run_id: None,
            kind: None,
            route_to: None,
            request_id: None,
        };
        self.store
            .command_as("system", |c, ctx| c.ask_create(ctx, &p))?;
        Ok(())
    }
}
