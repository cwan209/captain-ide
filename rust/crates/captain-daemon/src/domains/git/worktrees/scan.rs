//! Finds the directories under the workspace that look like repositories (system.repos). People
//! often keep them in folders (`<org>/<name>`), so it looks a few levels down, within limits that
//! keep a big workspace fast. No git runs here: the caller asks git about each one found.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};

use super::super::repo_guard::in_home;
use super::artifacts::ARTIFACTS;

/// How deep a repository may sit: `<name>`, `<org>/<name>`, `<group>/<subgroup>/<name>`.
const MAX_DEPTH: usize = 3;
/// Directories read before giving up. Nearer ones go first, so what is left out is the deepest.
const MAX_DIRS: usize = 2000;
/// In a person's home directory, macOS asks the person before a program may read these.
const PROTECTED: [&str; 7] = [
    "Desktop",
    "Documents",
    "Downloads",
    "Library",
    "Movies",
    "Music",
    "Pictures",
];

pub(super) struct Scan<'a> {
    pub workspace: &'a Path,
    /// Captain's own worktrees are in here: never listed, even inside the workspace.
    pub captain_home: &'a Path,
    pub user_home: Option<&'a Path>,
}

impl Scan<'_> {
    /// Paths relative to the workspace, as `--repo` takes them, sorted. Blocking.
    pub fn candidates(&self) -> Vec<String> {
        self.within(MAX_DIRS)
    }

    fn within(&self, max_dirs: usize) -> Vec<String> {
        // No workspace was set: launchd starts the daemon in `/`. Looking through the whole disk
        // took 90 seconds and made macOS ask the person about removable volumes.
        if self.workspace.parent().is_none() {
            return Vec::new();
        }
        // Inside a repository, only its direct children are looked at: what is deeper is its own
        // content (submodules, vendored code).
        let max_depth = if looks_like_repo(self.workspace) {
            1
        } else {
            MAX_DEPTH
        };
        let mut found = Vec::new();
        let mut read = 0;
        let mut queue = VecDeque::from([(self.workspace.to_path_buf(), 1)]);
        while let Some((dir, depth)) = queue.pop_front() {
            if read == max_dirs {
                tracing::warn!(
                    workspace = %self.workspace.display(),
                    max_dirs,
                    "too many directories to look for repositories in; deeper ones are not listed"
                );
                break;
            }
            read += 1;
            for child in subdirs(&dir) {
                if looks_like_repo(&child) {
                    // Someone's folder of worktrees repeats one repository many times.
                    if depth == 1 || !is_linked_worktree(&child) {
                        found.extend(self.name_of(&child));
                    }
                } else if depth < max_depth && self.may_enter(&child) {
                    queue.push_back((child, depth + 1));
                }
            }
        }
        found.sort();
        found
    }

    fn name_of(&self, dir: &Path) -> Option<String> {
        let rel = dir.strip_prefix(self.workspace).ok()?;
        rel.to_str().map(str::to_owned)
    }

    fn may_enter(&self, dir: &Path) -> bool {
        let Some(name) = dir.file_name().and_then(|n| n.to_str()) else {
            return false;
        };
        if name == "node_modules" {
            return false;
        }
        let parent = dir.parent();
        // What tasks without a repository made or cloned is not a repository to work in.
        if name == ARTIFACTS && parent == Some(self.workspace) {
            return false;
        }
        if PROTECTED.contains(&name) && parent == self.user_home {
            return false;
        }
        std::fs::canonicalize(dir).is_ok_and(|real| !in_home(self.captain_home, &real))
    }
}

/// Directories only: a symlink could lead out of the workspace or back into it.
fn subdirs(dir: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
        .map(|e| e.path())
        .collect();
    out.sort();
    out
}

/// It has a `.git`, or is laid out as a bare repository.
fn looks_like_repo(dir: &Path) -> bool {
    dir.join(".git").exists()
        || (dir.join("HEAD").is_file() && dir.join("objects").is_dir() && dir.join("refs").is_dir())
}

/// A linked worktree's `.git` is a file naming `<repository>/worktrees/<name>`; a submodule's
/// names `modules/` instead.
fn is_linked_worktree(dir: &Path) -> bool {
    std::fs::read_to_string(dir.join(".git")).is_ok_and(|s| {
        Path::new(s.trim())
            .parent()
            .is_some_and(|p| p.ends_with("worktrees"))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repo(at: &Path) {
        std::fs::create_dir_all(at.join(".git")).unwrap();
    }

    fn scan<'a>(ws: &'a Path, captain_home: &'a Path) -> Scan<'a> {
        Scan {
            workspace: ws,
            captain_home,
            user_home: None,
        }
    }

    #[test]
    fn finds_repositories_in_folders_and_stops_at_each() {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path();
        let home = ws.join("captain-home");
        for r in [
            "zeta",
            "acme/api",
            "acme/api/vendor/inner",
            "acme/tools/cli",
            "a/b/c/too-deep",
            "node_modules/pkg",
            "acme/node_modules/pkg",
            ".cache/hidden",
            "Artifacts/notes-1234/clone",
            "captain-home/worktrees/t_1",
        ] {
            repo(&ws.join(r));
        }
        for d in ["objects", "refs"] {
            std::fs::create_dir_all(ws.join("acme/bare.git").join(d)).unwrap();
        }
        std::fs::write(ws.join("acme/bare.git/HEAD"), "ref: refs/heads/main\n").unwrap();
        std::os::unix::fs::symlink(ws.join("acme"), ws.join("link")).unwrap();
        assert_eq!(
            scan(ws, &home).candidates(),
            ["acme/api", "acme/bare.git", "acme/tools/cli", "zeta"]
        );
    }

    #[test]
    fn worktrees_in_folders_are_left_out_and_submodules_are_not() {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path();
        for (at, gitdir) in [
            ("api-fix", "/r/api/.git/worktrees/api-fix"),
            ("api.worktrees/one", "/r/api/.git/worktrees/one"),
            ("acme/sub", "../../.git/modules/sub"),
        ] {
            std::fs::create_dir_all(ws.join(at)).unwrap();
            std::fs::write(ws.join(at).join(".git"), format!("gitdir: {gitdir}\n")).unwrap();
        }
        assert_eq!(
            scan(ws, &ws.join("none")).candidates(),
            ["acme/sub", "api-fix"]
        );
    }

    #[test]
    fn a_workspace_that_is_a_repository_lists_only_direct_children() {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path();
        for r in ["", "app", "vendor/lib"] {
            repo(&ws.join(r));
        }
        assert_eq!(scan(ws, &ws.join("none")).candidates(), ["app"]);
    }

    #[test]
    fn protected_home_folders_are_not_read() {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path();
        for r in ["Documents/app", "code/app", "code/Documents/app"] {
            repo(&ws.join(r));
        }
        let mut s = scan(ws, Path::new("/none"));
        assert_eq!(s.candidates().len(), 3);
        s.user_home = Some(ws);
        assert_eq!(s.candidates(), ["code/Documents/app", "code/app"]);
    }

    #[test]
    fn the_directory_limit_keeps_the_nearest() {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path();
        for r in ["app", "acme/api", "beta/api"] {
            repo(&ws.join(r));
        }
        let none = ws.join("none");
        assert_eq!(scan(ws, &none).within(1), ["app"]);
        assert_eq!(scan(ws, &none).within(2), ["acme/api", "app"]);
    }
}
