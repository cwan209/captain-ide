//! Claude's trust in the directories agents work in (§8.2): what the daemon may write itself, and
//! what a person said yes to.

use std::path::Path;

use captain_adapters::LaunchPlan;

use super::Runs;
use crate::supervisor;

impl Runs {
    /// The directories whose trust the daemon may write: the ones it made.
    pub(super) fn owned_dirs(&self) -> supervisor::trust::OwnedDirs {
        supervisor::trust::OwnedDirs {
            worktrees: self.opts.worktrees_dir.clone(),
            artifacts: self.worktrees.as_ref().map(|w| w.artifacts_dir()),
        }
    }

    /// Claude would stop at its trust dialog in `dir` (TS `Supervisor.trustBlocked`): untrusted,
    /// and not a directory Captain made itself, whose trust the daemon may write.
    pub async fn trust_blocked(&self, dir: &str) -> bool {
        use supervisor::trust::{GrantOptions, TrustState, claude_trust, grant_claude_trust};
        let Some(home) = self.opts.claude_config_home() else {
            return false;
        };
        let dir = dir.to_owned();
        let owned = self.owned_dirs();
        let backup_dir = self.opts.backups_dir.clone();
        tokio::task::spawn_blocking(move || {
            if claude_trust(&dir, &home) != TrustState::Untrusted {
                return false;
            }
            if !owned.contains(Path::new(&dir)) {
                return true;
            }
            grant_claude_trust(
                std::slice::from_ref(&dir),
                &GrantOptions {
                    home: home.clone(),
                    backup_dir,
                },
            );
            claude_trust(&dir, &home) == TrustState::Untrusted
        })
        .await
        .unwrap_or(false)
    }

    /// The person said yes to trusting `dir` for Claude (Captain's workspace card, #393): write
    /// it, whoever owns the directory. True once Claude's config has it.
    pub async fn grant_person_trust(&self, dir: &str) -> bool {
        use supervisor::trust::{GrantOptions, TrustState, claude_trust, grant_claude_trust};
        let Some(home) = self.opts.claude_config_home() else {
            return false;
        };
        let dir = dir.to_owned();
        let backup_dir = self.opts.backups_dir.clone();
        tokio::task::spawn_blocking(move || {
            let opts = GrantOptions {
                home: home.clone(),
                backup_dir,
            };
            grant_claude_trust(std::slice::from_ref(&dir), &opts);
            claude_trust(&dir, &home) != TrustState::Untrusted
        })
        .await
        .unwrap_or(false)
    }

    /// Trust every directory of the task's tree in one write, right before the spawn (§8.2), so
    /// the tree's first agent starts with all its workers' entries already in ~/.claude.json.
    pub(super) async fn trust_tree(&self, task_id: &str, plan: &LaunchPlan) {
        // Only a claude in a terminal shows the dialog, and only its plan has the precondition.
        if plan.preconditions.is_empty() {
            return;
        }
        let (Some(w), Some(home)) = (&self.worktrees, self.opts.claude_config_home()) else {
            return;
        };
        let dirs = match w.tree_dirs(task_id) {
            Ok(d) => d,
            Err(e) => {
                tracing::warn!(task_id, error = %e, "tree trust not written");
                return;
            }
        };
        let owned = self.owned_dirs();
        let backup_dir = self.opts.backups_dir.clone();
        let _ = tokio::task::spawn_blocking(move || {
            use supervisor::trust::{GrantOptions, TrustState, claude_trust, grant_claude_trust};
            // As the precondition: only a definite "untrusted" is written.
            let missing: Vec<String> = dirs
                .into_iter()
                .filter(|d| owned.contains(Path::new(d)))
                .filter(|d| claude_trust(d, &home) == TrustState::Untrusted)
                .collect();
            if !missing.is_empty() {
                grant_claude_trust(&missing, &GrantOptions { home, backup_dir });
            }
        })
        .await;
    }
}
