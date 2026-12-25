//! Build output of finished tasks. Every Rust task kept its own `target/` until it was archived,
//! about 11 GB each, and a few of them filled the Mac (#581); 15 finished parts of a website kept
//! 2.6 GB (12/25). A subtask that was merged gives it up once nothing happened there for a while:
//! its work goes on in its parent's worktree. Any other finished task keeps it for its next build
//! until the disk gets full.
//!
//! Only directories that git ignores as a whole, and that their tool makes anew: marked as a cache
//! that may be deleted at any time (<https://bford.info/cachedir/>), as Cargo does, or with a name
//! only one tool uses ([`MADE_ANEW`]). `dist/` or `data/` could hold anything, and an ignored `.env`
//! or database may be the only copy, so they stay. Installed dependencies stay too, but share their
//! files (`shared_deps.rs`).
//!
//! The person may be building or trying out a finished task in a terminal of their own. No run
//! says so, so a worktree that any process works in, runs a program from or was told about is left
//! alone too.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use captain_core::domains::runs::RunListParams;
use captain_core::domains::trials::TrialListParams;
use captain_core::{TaskIntent, TrialState, WorktreeRecord};
use captain_protocol::CaptainError;
use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

use super::Worktrees;
use super::cleanup::remove_all;
use super::shared_deps::Shared;

const TAG: &str = "CACHEDIR.TAG";
const SIGNATURE: &[u8] = b"Signature: 8a477f597d28d172789f06886806bc55";

/// Build folders of web frameworks, which mark nothing. Each is written whole by the next build.
const MADE_ANEW: [&str; 5] = [".next", ".nuxt", ".svelte-kit", ".angular", ".parcel-cache"];

/// Beside the worktrees: what goes is moved here first, in one step, so that an agent started again
/// meanwhile does not build in a folder that is being deleted.
const GOING: &str = "worktrees-going";

/// How often a worktree that something works in is looked at before it is left alone.
const LOOKS: usize = 3;

pub(crate) fn is_marked_cache(dir: &Path) -> bool {
    std::fs::read(dir.join(TAG)).is_ok_and(|b| b.starts_with(SIGNATURE))
}

fn is_made_anew(dir: &Path) -> bool {
    dir.file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| MADE_ANEW.contains(&n))
        || (is_marked_cache(dir) && !has_python_env(dir))
}

/// Whether `dir` is an installed Python environment or, as `direnv` keeps them, has one right in
/// it. `uv` and `virtualenv` mark theirs as a cache, but only an install brings back what is in it.
fn has_python_env(dir: &Path) -> bool {
    let is_env = |d: &Path| d.join("pyvenv.cfg").exists();
    let inside = || std::fs::read_dir(dir).into_iter().flatten().flatten();
    is_env(dir) || inside().any(|e| is_env(&e.path()))
}

/// Whose build output goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Tidy {
    /// The disk gets full: every finished task's.
    Finished,
    /// Of merged subtasks where nothing happened since this time (ISO).
    MergedBefore(String),
}

/// What earlier rounds did.
#[derive(Debug, Default)]
pub(super) struct Tidied {
    /// Merged subtasks that were tidied, and when something had last happened there: until
    /// something does again, there is nothing to look for.
    merged: HashMap<String, String>,
    shared: Shared,
}

/// Whether a process works in `dir`, runs a program from it or has it in its arguments
/// (`next start /…/worktrees/t_1`), of those this user may see.
fn is_used(dir: &Path) -> bool {
    let mut sys = System::new();
    sys.refresh_processes_specifics(
        ProcessesToUpdate::All,
        ProcessRefreshKind::new()
            .with_cwd(UpdateKind::Always)
            .with_exe(UpdateKind::Always)
            .with_cmd(UpdateKind::Always),
    );
    let name = dir.as_os_str().as_encoded_bytes();
    sys.processes().values().any(|p| {
        let told = |a: &std::ffi::OsString| {
            let a = a.as_encoded_bytes();
            a.windows(name.len()).any(|part| part == name)
        };
        let at = |d: Option<&Path>| d.is_some_and(|d| d.starts_with(dir));
        at(p.cwd()) || at(p.exe()) || p.cmd().iter().any(told)
    })
}

/// Asked anew for each worktree: deleting the one before may have taken a while. More than once,
/// because what a run that just ended started may still be on its way out.
async fn is_in_use(worktree: &Path) -> Result<bool, CaptainError> {
    // The system names folders without links (`/private/var` for `/var` on macOS).
    let real = worktree
        .canonicalize()
        .unwrap_or_else(|_| worktree.to_owned());
    for look in 0..LOOKS {
        if look > 0 {
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        let (real, named) = (real.clone(), worktree.to_owned());
        let used = move || is_used(&real) || (named != real && is_used(&named));
        let used = tokio::task::spawn_blocking(used).await;
        if !used.map_err(|e| super::internal(e.to_string()))? {
            return Ok(false);
        }
    }
    Ok(true)
}

fn take_away(dir: &Path, going: &Path) -> Result<(), CaptainError> {
    static NTH: AtomicU64 = AtomicU64::new(0);
    let to = going.join(NTH.fetch_add(1, Ordering::Relaxed).to_string());
    // Another disk, or the name is taken: then where it is.
    let moved = std::fs::create_dir_all(going).and_then(|()| std::fs::rename(dir, &to));
    remove_all(if moved.is_ok() { &to } else { dir })?;
    let _ = std::fs::remove_dir(going);
    Ok(())
}

impl Worktrees {
    /// Deletes it from the worktree of every finished task where nobody works, and shares the
    /// dependencies there; how many directories went.
    pub async fn drop_build_output(&self, whose: &Tidy) -> Result<usize, CaptainError> {
        // One round at a time: the disk may get full during one.
        let mut tidied = self.tidied.lock().await;
        // Left by a daemon that stopped before it was done.
        let left = self.going();
        let _ = tokio::task::spawn_blocking(move || remove_all(&left)).await;
        let mut dropped = 0;
        for w in self.store().query(captain_core::Core::worktrees_all)? {
            let path = Path::new(&w.path);
            if w.removed_at.is_some() || !self.is_owned(path) || !path.is_dir() {
                continue;
            }
            let Some(since) = self.at_rest_since(&w, whose)? else {
                continue;
            };
            let known = tidied.merged.get(&w.task_id) == Some(&since);
            if known && *whose != Tidy::Finished {
                continue;
            }
            // Asked again right before its files go: the task may have been reopened a moment ago.
            if is_in_use(path).await? || self.at_rest_since(&w, whose)?.is_none() {
                continue;
            }
            // One broken worktree must not keep the others full.
            match self.drop_build_output_in(path).await {
                Ok(n) => dropped += n,
                Err(e) => {
                    tracing::warn!(path = w.path, error = %e, "could not delete build output");
                }
            }
            if let Err(e) = self.share_deps(&w.repo, path, &mut tidied.shared).await {
                tracing::warn!(path = w.path, error = %e, "could not share dependencies");
            }
            tidied.merged.insert(w.task_id, since);
        }
        if *whose == Tidy::Finished {
            dropped += self.drop_build_output_of_evals().await?;
        }
        Ok(dropped)
    }

    fn going(&self) -> PathBuf {
        self.d.worktrees_dir.with_file_name(GOING)
    }

    /// An ended eval has one `target/` per variant until the person picks one.
    async fn drop_build_output_of_evals(&self) -> Result<usize, CaptainError> {
        let mut dropped = 0;
        for t in self
            .store()
            .query(|c| c.trial_list(&TrialListParams::default()))?
        {
            if t.trial.state == TrialState::Running {
                continue;
            }
            for v in &t.variants {
                let path = Path::new(&v.worktree_path);
                if !self.is_owned(path) || !path.is_dir() || is_in_use(path).await? {
                    continue;
                }
                match self.drop_build_output_in(path).await {
                    Ok(n) => dropped += n,
                    Err(e) => {
                        tracing::warn!(path = v.worktree_path, error = %e, "could not delete build output");
                    }
                }
            }
        }
        Ok(dropped)
    }

    /// When something last happened in a worktree that `whose` names and nobody works in.
    fn at_rest_since(
        &self,
        w: &WorktreeRecord,
        whose: &Tidy,
    ) -> Result<Option<String>, CaptainError> {
        let of = |live| RunListParams {
            task_id: Some(w.task_id.clone()),
            live,
            ..RunListParams::default()
        };
        self.store().query(|c| {
            let task = c.task_row(&w.task_id)?;
            let over = matches!(task.intent, TaskIntent::Done | TaskIntent::Cancelled);
            if !over || !c.run_list(&of(Some(true)))?.items.is_empty() {
                return Ok(None);
            }
            let runs = c.run_list(&of(None))?.items;
            let ended = runs.into_iter().filter_map(|r| r.ended_at);
            let since = ended.fold(task.updated_at, Ord::max);
            Ok(match whose {
                Tidy::Finished => true,
                Tidy::MergedBefore(then) => {
                    let merged = task.parent_id.is_some() && w.merged_sha.is_some();
                    merged && task.intent == TaskIntent::Done && since < *then
                }
            }
            .then_some(since))
        })
    }

    async fn drop_build_output_in(&self, worktree: &Path) -> Result<usize, CaptainError> {
        let mut dropped = 0;
        for dir in self.ignored_dirs(worktree).await? {
            let at = worktree.join(dir);
            if !is_made_anew(&at) {
                continue;
            }
            let (gone, going) = (at.clone(), self.going());
            tokio::task::spawn_blocking(move || take_away(&gone, &going))
                .await
                .map_err(|e| super::internal(e.to_string()))??;
            tracing::info!(path = %at.display(), "build output of a finished task deleted");
            dropped += 1;
        }
        Ok(dropped)
    }

    /// What git ignores as a whole, from the top of the worktree.
    pub(super) async fn ignored_dirs(&self, worktree: &Path) -> Result<Vec<String>, CaptainError> {
        let args = ["status", "--porcelain", "-z", "--ignored=matching"];
        let listed = self.g(worktree, &args).await?;
        let ignored = listed.split('\0').filter_map(|l| l.strip_prefix("!! "));
        // Only a directory ends in a slash; a link to one does not.
        Ok(ignored
            .filter(|d| d.ends_with('/'))
            .map(str::to_owned)
            .collect())
    }
}

#[cfg(test)]
#[path = "build_output_tests.rs"]
mod tests;
