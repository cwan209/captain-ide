//! Caches and build outputs kept out of agents' commits (desktop acceptance 12/20: a worker
//! committed `__pycache__/*.pyc` in a repository with no `.gitignore` for it). The daemon adds the
//! common patterns to the repository's `info/exclude` when it makes a worktree: that file is
//! local to this clone and shared by every worktree, so the repository's own `.gitignore` stays the
//! person's. Tracked files are not affected. The block is marked; deleting it undoes it, and it is
//! written once per repository.
//!
//! Agents can write the common git directory (a worktree commits into it), so a symlink there is
//! never followed: the daemon would otherwise append to whatever file it points at.

use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

/// The same set `is_build_junk` reports when a worker leaves it behind.
const PATTERNS: &[&str] = &[
    "__pycache__/",
    "*.py[co]",
    ".pytest_cache/",
    ".mypy_cache/",
    ".ruff_cache/",
    ".hypothesis/",
    ".tox/",
    ".nox/",
    "node_modules/",
    ".DS_Store",
];

const BEGIN: &str =
    "# captain: caches and build outputs agents must not commit (remove this block to undo)";
const END: &str = "# end captain";

/// Adds the block to `<common_dir>/info/exclude` unless it is there; `true` when it was added.
pub(super) fn add_cache_excludes(common_dir: &Path) -> io::Result<bool> {
    let info = common_dir.join("info");
    match fs::symlink_metadata(&info) {
        Ok(m) if !m.is_dir() => return Err(not_plain(&info)),
        Ok(_) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => fs::create_dir(&info)?,
        Err(e) => return Err(e),
    }
    let path = info.join("exclude");
    let mut file = OpenOptions::new()
        .read(true)
        .append(true)
        .create(true)
        .custom_flags(nix::libc::O_NOFOLLOW)
        .open(&path)?;
    if !file.metadata()?.is_file() {
        return Err(not_plain(&path));
    }
    let mut text = String::new();
    file.read_to_string(&mut text)?;
    if text.lines().any(|l| l == BEGIN) {
        return Ok(false);
    }
    let mut block = String::new();
    if !text.is_empty() && !text.ends_with('\n') {
        block.push('\n');
    }
    block.push_str(BEGIN);
    block.push('\n');
    for p in PATTERNS {
        block.push_str(p);
        block.push('\n');
    }
    block.push_str(END);
    block.push('\n');
    file.write_all(block.as_bytes())?;
    Ok(true)
}

fn not_plain(path: &Path) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        format!("{} is not a plain file or directory", path.display()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_block_is_added_once_after_what_is_there() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("info")).unwrap();
        fs::write(dir.path().join("info/exclude"), "*.log").unwrap();
        assert!(add_cache_excludes(dir.path()).unwrap());
        assert!(!add_cache_excludes(dir.path()).unwrap());
        let text = fs::read_to_string(dir.path().join("info/exclude")).unwrap();
        assert!(text.starts_with("*.log\n# captain:"));
        assert_eq!(text.matches("__pycache__/").count(), 1);
        assert!(text.ends_with("# end captain\n"));
    }

    #[test]
    fn a_missing_info_directory_is_made() {
        let dir = tempfile::tempdir().unwrap();
        assert!(add_cache_excludes(dir.path()).unwrap());
        assert!(dir.path().join("info/exclude").is_file());
    }

    #[test]
    fn a_symlinked_exclude_file_is_never_written_through() {
        let dir = tempfile::tempdir().unwrap();
        let outside = dir.path().join("outside");
        fs::write(&outside, "").unwrap();
        fs::create_dir(dir.path().join("info")).unwrap();
        std::os::unix::fs::symlink(&outside, dir.path().join("info/exclude")).unwrap();
        assert!(add_cache_excludes(dir.path()).is_err());
        assert_eq!(fs::read_to_string(&outside).unwrap(), "");
    }

    #[test]
    fn a_symlinked_info_directory_is_never_written_through() {
        let dir = tempfile::tempdir().unwrap();
        let outside = dir.path().join("elsewhere");
        fs::create_dir(&outside).unwrap();
        std::os::unix::fs::symlink(&outside, dir.path().join("info")).unwrap();
        assert!(add_cache_excludes(dir.path()).is_err());
        assert!(!outside.join("exclude").exists());
    }
}
