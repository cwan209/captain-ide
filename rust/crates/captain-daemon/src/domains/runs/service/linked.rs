//! Opens the folders a worker's task names (`git/worktrees/linked.rs`): copies each one, writes
//! down where the copy is, and returns those that may go into the run's sandbox.

use captain_core::domains::tasks::LogParams;

use super::Runs;
use crate::domains::git::worktrees::linked::keep_copy;

impl Runs {
    pub(super) async fn open_linked(&self, task: &str, first_message: &str) -> Vec<String> {
        let Some(w) = &self.worktrees else {
            return Vec::new();
        };
        let busy = match self.store.query(captain_core::Core::runs_active) {
            Ok(runs) => runs.into_iter().map(|r| r.run.cwd).collect::<Vec<_>>(),
            Err(_) => return Vec::new(),
        };
        let folders = w.linked_folders(task, first_message, &busy);
        let mut open = Vec::new();
        for folder in folders.unwrap_or_default() {
            let store = self.opts.backups_dir.join("folders");
            let (from, now) = (folder.clone(), self.rt.clock.now_ms());
            let kept = tokio::task::spawn_blocking(move || keep_copy(&from, &store, now)).await;
            let Ok(Some(kept)) = kept else { continue };
            let p = LogParams {
                id: task.to_owned(),
                kind: "note".into(),
                text: format!(
                    "This task may change files in {}. A copy from before is kept for 30 days: {}",
                    folder.display(),
                    kept.display()
                ),
            };
            // Without the note nobody would find the copy.
            if self
                .store
                .command_as("system", |c, ctx| c.task_log(ctx, &p))
                .is_ok()
            {
                open.push(folder.display().to_string());
            }
        }
        open
    }
}
