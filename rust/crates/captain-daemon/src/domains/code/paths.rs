//! Paths callers pass to the code methods. The agent owns the worktree, so a link to ~/.ssh would
//! otherwise read the person's keys for any caller.

use std::path::{Component, Path, PathBuf};

use captain_protocol::{CaptainError, ErrorCode};

/// A caller's path, made relative and safe to join to a root: no absolute paths, no `..`, no NUL.
/// Links are checked separately ([`inside`]), once the file is known to exist.
pub fn clean_rel(input: &str) -> Result<String, CaptainError> {
    if input.contains('\0') || input.starts_with('/') || input.starts_with('\\') {
        return Err(CaptainError::new(
            ErrorCode::Validation,
            format!("path must be relative to the worktree: {input}"),
        ));
    }
    // posix.normalize: drop `.` and empty parts, fold `x/..`, keep leading `..`.
    let mut parts: Vec<&str> = Vec::new();
    let unified = input.replace('\\', "/");
    for part in unified.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                if parts.last().is_some_and(|p| *p != "..") {
                    parts.pop();
                } else {
                    parts.push("..");
                }
            }
            p => parts.push(p),
        }
    }
    let norm = parts.join("/");
    if norm.is_empty() || norm == ".." || norm.starts_with("../") {
        return Err(CaptainError::new(
            ErrorCode::Validation,
            format!("path leaves the worktree: {input}"),
        ));
    }
    Ok(norm)
}

fn leaves(rel: &str) -> CaptainError {
    CaptainError::new(
        ErrorCode::Forbidden,
        format!("path leaves the worktree: {rel}"),
    )
}

/// The real path of `rel` under `root`, refused if a link leads it out of the root.
pub fn inside(root: &Path, rel: &str) -> Result<PathBuf, CaptainError> {
    let real_root = std::fs::canonicalize(root)
        .map_err(|e| CaptainError::new(ErrorCode::NotFound, format!("{}: {e}", root.display())))?;
    let Ok(resolved) = std::fs::canonicalize(root.join(rel)) else {
        // Missing: refuse the same way as a link out when any part of the path is a link, so a
        // dangling link can't tell a caller whether a path outside the worktree exists.
        let mut dir = root.to_path_buf();
        for part in rel.split('/') {
            dir.push(part);
            match std::fs::symlink_metadata(&dir) {
                Ok(m) if m.file_type().is_symlink() => return Err(leaves(rel)),
                Ok(_) => {}
                Err(_) => break,
            }
        }
        return Err(CaptainError::new(
            ErrorCode::NotFound,
            format!("no such file: {rel}"),
        ));
    };
    match resolved.strip_prefix(&real_root) {
        Ok(r)
            if r.components().next().is_some()
                && r.components().all(|c| matches!(c, Component::Normal(_))) =>
        {
            Ok(resolved)
        }
        _ => Err(leaves(rel)),
    }
}

#[must_use]
pub fn is_file(path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|m| m.is_file())
}

/// git's own test: a NUL in the first 8000 bytes.
#[must_use]
pub fn looks_binary(buf: &[u8]) -> bool {
    buf.iter().take(8000).any(|b| *b == 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_rel_cases() {
        assert_eq!(clean_rel("a/./b//c/").unwrap(), "a/b/c");
        assert_eq!(clean_rel("a/../b").unwrap(), "b");
        assert_eq!(clean_rel("a\\b").unwrap(), "a/b");
        for bad in [
            "/etc/passwd",
            "\\x",
            "..",
            "../x",
            "a/../..",
            ".",
            "",
            "a\0b",
        ] {
            let e = clean_rel(bad).unwrap_err();
            assert_eq!(e.code(), ErrorCode::Validation, "{bad}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn links_out_are_refused() {
        let d = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("secret"), "k").unwrap();
        std::fs::write(d.path().join("ok.txt"), "hi").unwrap();
        std::os::unix::fs::symlink(outside.path().join("secret"), d.path().join("out")).unwrap();
        std::os::unix::fs::symlink(outside.path().join("missing"), d.path().join("dangling"))
            .unwrap();
        std::os::unix::fs::symlink("ok.txt", d.path().join("in")).unwrap();
        assert!(inside(d.path(), "ok.txt").is_ok());
        assert!(inside(d.path(), "in").is_ok());
        assert_eq!(
            inside(d.path(), "out").unwrap_err().code(),
            ErrorCode::Forbidden
        );
        assert_eq!(
            inside(d.path(), "dangling").unwrap_err().code(),
            ErrorCode::Forbidden
        );
        assert_eq!(
            inside(d.path(), "nope").unwrap_err().code(),
            ErrorCode::NotFound
        );
    }

    #[test]
    fn binary() {
        assert!(looks_binary(b"ab\0c"));
        assert!(!looks_binary(b"abc"));
    }
}
