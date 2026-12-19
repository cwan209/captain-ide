//! Pinning git to the repository Captain recorded, never one an agent's files name.

use std::path::{Path, PathBuf};

use super::same_path;
use crate::domains::git::cmd::GitPin;

pub(super) fn refs(args: &[String]) -> Vec<&str> {
    args.iter().map(String::as_str).collect()
}

/// `-c` overrides that empty every filter driver named in `git config --name-only` output.
#[must_use]
pub fn filter_overrides(names: &str) -> Vec<String> {
    let mut drivers = std::collections::BTreeSet::new();
    for key in names.split('\n') {
        if let Some(rest) = key.trim().strip_prefix("filter.")
            && let Some((name, last)) = rest.rsplit_once('.')
            && !name.is_empty()
            && !last.is_empty()
        {
            drivers.insert(name.to_owned());
        }
    }
    drivers
        .into_iter()
        .flat_map(|n| {
            let mut out = Vec::new();
            for k in ["clean", "smudge", "process"] {
                out.push("-c".to_owned());
                out.push(format!("filter.{n}.{k}="));
            }
            out.push("-c".to_owned());
            out.push(format!("filter.{n}.required=false"));
            out
        })
        .collect()
}

/// A repository's directories from its top level (or, bare, its git directory), read from that
/// directory alone. A linked worktree's common directory is taken from where its git directory
/// sits, not from its `commondir` file, which sits in the common directory agents can write.
pub(super) fn pin_repo(repo: &Path) -> Result<GitPin, String> {
    let dotgit = repo.join(".git");
    match std::fs::metadata(&dotgit) {
        Ok(m) if m.is_dir() => Ok(GitPin::At {
            git_dir: dotgit.clone(),
            work_tree: Some(repo.to_path_buf()),
            common_dir: dotgit,
        }),
        Ok(m) if m.is_file() => {
            let git_dir = repo.join(read_gitfile(&dotgit)?);
            let linked = git_dir
                .parent()
                .filter(|p| p.file_name().is_some_and(|n| n == "worktrees"))
                .and_then(Path::parent)
                .filter(|_| git_dir.join("commondir").is_file());
            let common_dir = linked.map_or_else(|| git_dir.clone(), Path::to_path_buf);
            Ok(GitPin::At {
                git_dir,
                work_tree: Some(repo.to_path_buf()),
                common_dir,
            })
        }
        _ if repo.join("HEAD").is_file() && repo.join("objects").is_dir() => Ok(GitPin::At {
            git_dir: repo.to_path_buf(),
            work_tree: None,
            common_dir: repo.to_path_buf(),
        }),
        _ => Err(format!("{} is not a git repository", repo.display())),
    }
}

/// A task worktree's directories: `<common>/worktrees/<its name>` of the recorded repository.
pub(super) fn pin_worktree(repo: &Path, path: &Path) -> Result<GitPin, String> {
    let name = path
        .file_name()
        .ok_or_else(|| format!("{} has no name", path.display()))?;
    pin_worktree_as(repo, path, name)
}

/// As [`pin_worktree`], under an admin name other than the directory's own: a picked trial
/// variant's worktree keeps the name git gave it where it was made (`<task>-try-<k>`).
pub(super) fn pin_worktree_as(
    repo: &Path,
    path: &Path,
    name: &std::ffi::OsStr,
) -> Result<GitPin, String> {
    let GitPin::At { common_dir, .. } = pin_repo(repo)? else {
        return Err(format!("{} is not a git repository", repo.display()));
    };
    let git_dir = common_dir.join("worktrees").join(name);
    // A link here would point git at an index and HEAD outside the repository.
    if !std::fs::symlink_metadata(&git_dir).is_ok_and(|m| m.is_dir()) {
        return Err(format!(
            "{} is not registered as a worktree of {}",
            path.display(),
            repo.display()
        ));
    }
    Ok(GitPin::At {
        git_dir,
        work_tree: Some(path.to_path_buf()),
        common_dir,
    })
}

/// `path` is registered in `repo` under its own name: the admin directory's `gitdir` names it.
pub(super) fn check_registered(path: &Path, repo: &Path) -> Result<(), String> {
    let name = path
        .file_name()
        .ok_or_else(|| format!("{} has no name", path.display()))?;
    check_registered_as(path, repo, name)
}

pub(super) fn check_registered_as(
    path: &Path,
    repo: &Path,
    name: &std::ffi::OsStr,
) -> Result<(), String> {
    let GitPin::At { git_dir, .. } = pin_worktree_as(repo, path, name)? else {
        return Err(format!("{} is not a git repository", repo.display()));
    };
    let back = std::fs::read_to_string(git_dir.join("gitdir")).map_err(|e| e.to_string())?;
    let back = git_dir.join(back.trim());
    if back.file_name().is_some_and(|n| n == ".git")
        && back.parent().is_some_and(|p| same_path(p, path))
    {
        Ok(())
    } else {
        Err(format!(
            "{} is registered in {} under another name",
            path.display(),
            repo.display()
        ))
    }
}

fn read_gitfile(file: &Path) -> Result<PathBuf, String> {
    let text = std::fs::read_to_string(file).map_err(|e| format!("{}: {e}", file.display()))?;
    text.trim()
        .strip_prefix("gitdir:")
        .map(|d| PathBuf::from(d.trim()))
        .ok_or_else(|| format!("{} is not a gitfile", file.display()))
}
