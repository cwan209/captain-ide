//! Where a tree's `repo` may point (Luke 12/19). `git worktree add` runs the repository's own
//! config (filters, hooks) as the person, so an agent may only pick repositories under the
//! workspace; anything else is the person's call, and is checked again before a worktree is made.

use std::path::{Path, PathBuf};

use captain_core::ReadEventsParams;
use captain_protocol::CaptainError;
use serde_json::Value;

use crate::store::Store;

/// A `repo` value's directory: an absolute path, or a name under the workspace.
#[must_use]
pub fn repo_dir(workspace: &Path, repo: &str) -> PathBuf {
    if repo.starts_with('/') {
        PathBuf::from(repo)
    } else {
        workspace.join(repo)
    }
}

fn canonical(p: &Path) -> PathBuf {
    std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf())
}

/// `dir` with symlinks resolved when it is not one an agent may pick: outside the workspace, or in
/// Captain's home (worktrees, run directories). `None` for a directory under the workspace, and
/// for one that does not exist (resolving it reports that). No git runs here: the check comes
/// before any git runs in a directory an agent named.
#[must_use]
pub fn outside_workspace(workspace: &Path, captain_home: &Path, dir: &Path) -> Option<PathBuf> {
    let real = std::fs::canonicalize(dir).ok()?;
    let inside = real.starts_with(canonical(workspace)) && !in_home(captain_home, &real);
    (!inside).then_some(real)
}

/// Whether `real` (symlinks resolved) is in Captain's home: never a repository to work in.
#[must_use]
pub fn in_home(captain_home: &Path, real: &Path) -> bool {
    real.starts_with(canonical(captain_home))
}

/// Who last set a task's `repo`, and with which event: `None` when the log does not say (an older
/// database, or a repo never set).
pub fn repo_set_by(store: &Store, task_id: &str) -> Result<Option<(String, String)>, CaptainError> {
    let mut since = 0;
    let mut last = None;
    loop {
        let page = store.query(|c| {
            c.read_events(&ReadEventsParams {
                since,
                limit: Some(1000),
                actor: None,
                entity: Some("task".into()),
                entity_id: Some(task_id.to_owned()),
            })
        })?;
        let Some(end) = page.last().map(|e| e.seq) else {
            break;
        };
        for e in &page {
            let sets_repo = if e.kind == "task.created" {
                e.payload
                    .get("task")
                    .and_then(|t| t.get("repo"))
                    .is_some_and(|r| !r.is_null())
            } else {
                e.payload
                    .get("after")
                    .and_then(Value::as_object)
                    .is_some_and(|a| a.contains_key("repo"))
            };
            if sets_repo {
                last = Some((e.actor.clone(), e.kind.clone()));
            }
        }
        if page.len() < 1000 {
            break;
        }
        since = end;
    }
    Ok(last)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn symlinks_are_followed_and_home_is_never_inside() {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path().join("ws");
        let home = ws.join(".captain");
        let out = dir.path().join("elsewhere");
        for d in [&ws.join("app"), &home.join("worktrees/t_1"), &out] {
            std::fs::create_dir_all(d).unwrap();
        }
        std::os::unix::fs::symlink(&out, ws.join("link")).unwrap();
        assert_eq!(outside_workspace(&ws, &home, &ws.join("app")), None);
        assert_eq!(outside_workspace(&ws, &home, &ws), None);
        assert_eq!(
            outside_workspace(&ws, &home, &ws.join("link")),
            Some(std::fs::canonicalize(&out).unwrap())
        );
        assert!(outside_workspace(&ws, &home, &ws.join("app/../../elsewhere")).is_some());
        assert!(outside_workspace(&ws, &home, &home.join("worktrees/t_1")).is_some());
        assert_eq!(outside_workspace(&ws, &home, &ws.join("missing")), None);
    }
}
