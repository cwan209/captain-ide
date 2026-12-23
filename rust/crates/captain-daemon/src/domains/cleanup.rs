//! What a task delete leaves to do after core committed (§5.9 step 3), and the files no task or run
//! accounts for (step 4). Runs after `task.delete` and again at startup, so a crash in between only
//! delays the removal.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use captain_core::domains::cleanup::ReportParams;
use captain_core::{CleanupItemKind, CleanupJob, CleanupResult, CleanupState};
use captain_protocol::CaptainError;

use super::git::Worktrees;
use super::run_tmp;
use crate::store::Store;

/// Where a run's keyframes live: beside its log (TS `keyframeDirOf`).
#[must_use]
pub fn keyframe_dir_of(log_path: &Path) -> PathBuf {
    let mut s = log_path.as_os_str().to_owned();
    s.push(".kf");
    PathBuf::from(s)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Removal {
    pub path: PathBuf,
    pub dir: bool,
    pub keyframes: Option<PathBuf>,
}

/// What deleting a run's log removes: the whole run directory when the log sits directly in
/// `runs/<id>/`, otherwise only the file, plus its keyframe directory when that is under the runs
/// directory. Anything outside it is never a directory delete: a corrupt or foreign path must not
/// take a tree with it.
#[must_use]
pub fn removal_target(log_path: &Path, runs_dir: &Path) -> Removal {
    let file = Removal {
        path: log_path.to_path_buf(),
        dir: false,
        keyframes: None,
    };
    if !log_path.is_absolute() {
        return file;
    }
    let Some(parent) = log_path.parent() else {
        return file;
    };
    match parent.strip_prefix(runs_dir) {
        Ok(rel) if rel.components().count() == 1 => Removal {
            path: parent.to_path_buf(),
            dir: true,
            keyframes: None,
        },
        Ok(_) => Removal {
            keyframes: Some(keyframe_dir_of(log_path)),
            ..file
        },
        Err(_) => file,
    }
}

fn size_of(path: &Path) -> u64 {
    let Ok(m) = std::fs::symlink_metadata(path) else {
        return 0;
    };
    if !m.is_dir() {
        return m.len();
    }
    std::fs::read_dir(path).map_or(0, |rd| {
        rd.filter_map(Result::ok).map(|e| size_of(&e.path())).sum()
    })
}

/// Bytes a delete would free, for `task.delete`'s preview. Missing paths count 0.
#[must_use]
pub fn bytes_of(log_paths: &[String], runs_dir: &Path) -> u64 {
    log_paths
        .iter()
        .map(|p| {
            let t = removal_target(Path::new(p), runs_dir);
            let main = if t.path.is_absolute() {
                size_of(&t.path)
            } else {
                0
            };
            main + t.keyframes.as_deref().map_or(0, size_of)
        })
        .sum()
}

fn rm(path: &Path, dir: bool) -> std::io::Result<()> {
    let r = if dir {
        std::fs::remove_dir_all(path)
    } else {
        std::fs::remove_file(path)
    };
    match r {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

/// Remove every unfinished file item of a job.
fn purge_files(job: &CleanupJob, runs_dir: &Path) -> Vec<CleanupResult> {
    let mut out = Vec::new();
    for item in &job.items {
        if item.done || item.kind != CleanupItemKind::File {
            continue;
        }
        let t = removal_target(Path::new(&item.target), runs_dir);
        if !t.path.is_absolute() {
            out.push(CleanupResult {
                target: item.target.clone(),
                error: Some("relative log path; remove it by hand".into()),
            });
            continue;
        }
        if t.dir {
            run_tmp::remove_of(&t.path);
        }
        let r = rm(&t.path, t.dir)
            .and_then(|()| t.keyframes.as_deref().map_or(Ok(()), |k| rm(k, true)));
        out.push(CleanupResult {
            target: item.target.clone(),
            error: r.err().map(|e| e.to_string()),
        });
    }
    out
}

/// Work through cleanup jobs: all pending ones, or one.
pub async fn run_cleanups(
    store: &Store,
    worktrees: &Worktrees,
    runs_dir: &Path,
    only: Option<&str>,
) -> Result<(), CaptainError> {
    for job in store.query(captain_core::Core::cleanup_pending)? {
        if only.is_some_and(|j| j != job.id) {
            continue;
        }
        let mut results = purge_files(&job, runs_dir);
        results.extend(
            worktrees
                .purge(&job)
                .await
                .into_iter()
                .map(|r| CleanupResult {
                    target: r.target,
                    error: r.error,
                }),
        );
        if results.is_empty() {
            continue;
        }
        let p = ReportParams {
            id: job.id.clone(),
            results,
        };
        let after = store
            .command_as("system", |c, ctx| c.cleanup_report(ctx, &p))?
            .job;
        if after.state == CleanupState::NeedsAttention {
            let errors: Vec<&str> = after
                .items
                .iter()
                .filter(|i| i.error.is_some())
                .map(|i| i.target.as_str())
                .collect();
            tracing::warn!(job = job.id, ?errors, "cleanup job needs attention");
        }
    }
    Ok(())
}

/// Run directories no run row accounts for (§5.9 step 4). Listed, never deleted here.
pub fn orphan_run_dirs(store: &Store, runs_dir: &Path) -> Vec<String> {
    let Ok(rd) = std::fs::read_dir(runs_dir) else {
        return Vec::new();
    };
    let mut out: Vec<String> = rd
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            store.query(|c| c.run_get(&name)).is_err()
        })
        .map(|e| e.path().to_string_lossy().into_owned())
        .collect();
    out.sort();
    out
}

/// Remove one orphaned run directory, after checking again that it still is one.
pub fn remove_orphan_run_dir(store: &Store, runs_dir: &Path, path: &Path) -> bool {
    if !orphan_run_dirs(store, runs_dir)
        .iter()
        .any(|p| Path::new(p) == path)
    {
        return false;
    }
    run_tmp::remove_of(path);
    rm(path, true).is_ok()
}

/// What `task.delete` and `system.*` need, bundled.
#[derive(Debug, Clone)]
pub struct Cleanup {
    pub store: Arc<Store>,
    pub worktrees: Arc<Worktrees>,
    pub runs_dir: PathBuf,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn targets() {
        let runs = Path::new("/h/runs");
        let t = removal_target(Path::new("/h/runs/r_1/out.log"), runs);
        assert!(t.dir);
        assert_eq!(t.path, Path::new("/h/runs/r_1"));
        let t = removal_target(Path::new("/h/runs/a/b/out.log"), runs);
        assert!(!t.dir);
        assert_eq!(t.keyframes.unwrap(), Path::new("/h/runs/a/b/out.log.kf"));
        let t = removal_target(Path::new("/etc/x.log"), runs);
        assert!(!t.dir && t.keyframes.is_none());
        assert!(
            !removal_target(Path::new("rel.log"), runs)
                .path
                .is_absolute()
        );
    }

    #[test]
    fn bytes_and_orphans() {
        let d = tempfile::tempdir().unwrap();
        let runs = d.path().join("runs");
        std::fs::create_dir_all(runs.join("r_gone")).unwrap();
        std::fs::write(runs.join("r_gone/out.log"), "12345").unwrap();
        let log = runs.join("r_gone/out.log").to_string_lossy().into_owned();
        assert_eq!(bytes_of(&[log], &runs), 5);
        let rt = crate::testkit::runtime();
        let st = crate::testkit::store(&rt);
        let o = orphan_run_dirs(&st, &runs);
        assert_eq!(o.len(), 1);
        assert!(remove_orphan_run_dir(&st, &runs, Path::new(&o[0])));
        assert!(!runs.join("r_gone").exists());
    }
}
