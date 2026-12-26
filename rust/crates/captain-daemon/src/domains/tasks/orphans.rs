//! Files on disk no task or run accounts for: found, reported and removed.

use std::path::Path;

use captain_core::domains::asks::DismissParams;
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

pub(super) const ORPHAN_ASK: &str = "Quoll found files no task or run accounts for";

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
        if !removed.is_empty() {
            self.tell_orphans(false).await?;
        }
        Ok(json!({ "removed": removed, "skipped": skipped }))
    }

    /// Startup after recovery: the cleanup jobs a crash left pending (§5.9 step 3) and the
    /// archives it cut off, then the orphan scan (step 4), which lists and asks but never deletes.
    pub async fn run_pending_cleanups(&self) -> Result<(), CaptainError> {
        cleanup::run_cleanups(&self.store, &self.worktrees, &self.rt.config.runs_dir, None).await?;
        self.finish_archives().await?;
        self.worktrees.clear_unfinished_variants().await;
        self.tell_orphans(true).await
    }

    /// One open ask at a time says what is there now; the person removes what they confirm with
    /// `capi orphans remove`. The first card stayed when the files were gone, after a restart too
    /// (exploratory TQ52, 12/23).
    async fn tell_orphans(&self, unasked: bool) -> Result<(), CaptainError> {
        let mut all = cleanup::orphan_run_dirs(&self.store, &self.rt.config.runs_dir);
        all.extend(self.worktrees.orphans()?);
        let mut open = self.store.query(|c| {
            c.ask_all(&AskListParams {
                state: Some(AskState::Open),
                ..AskListParams::default()
            })
        })?;
        open.retain(|a| a.is_card(AskReason::OrphanFiles, ORPHAN_ASK));
        // The person closed it and is tidying up.
        if open.is_empty() && !unasked {
            return Ok(());
        }
        let mut shown = Vec::new();
        for p in all.iter().take(20) {
            shown.push(match self.worktrees.uncommitted_in(Path::new(p)).await {
                0 => format!("- {p}"),
                n => format!("- {p} (uncommitted files: {n})"),
            });
        }
        if all.len() > 20 {
            shown.push(format!("- … and {} more", all.len() - 20));
        }
        let body = format!(
            "{ORPHAN_ASK} ({}):\n{}\n\nNothing was deleted. Check them, then `capi orphans list` and `capi orphans remove --params '{{\"paths\":[…]}}' --yes` for the ones to go. Uncommitted files are put on a branch first.",
            all.len(),
            shown.join("\n")
        );
        if !all.is_empty() && open.iter().any(|a| a.text() == body) {
            return Ok(());
        }
        for a in open {
            let p = DismissParams {
                id: a.id,
                reason: Some("the files on disk changed".into()),
            };
            self.store
                .command_as("system", |c, ctx| c.ask_dismiss(ctx, &p))?;
        }
        if all.is_empty() {
            return Ok(());
        }
        tracing::warn!(orphans = ?all, "orphans found");
        let p = CreateAskParams {
            goes_on_with: None,
            reason: Some(AskReason::OrphanFiles),
            options: Vec::new(),
            body,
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
