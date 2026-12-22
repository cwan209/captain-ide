//! `capi hook PreToolUse --keep-out <captain home> <own directory>`: Captain's own files, and the
//! files of other tasks under its folder, are not an agent's to change. The sandbox holds this for
//! Bash; Claude's file tools do not run in it, and a deny rule cannot leave the run's own worktree
//! open, so this hook decides for them.

use std::ffi::OsString;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Component, Path, PathBuf};

use serde_json::{Value, json};

const REFUSED: &str = "Captain: this file belongs to Captain or to another task. Change files in \
your own working directory; if another task's files must change, ask with `capi ask create`.";

/// The refusal for `payload`, or `None` to leave the call to Claude's own rules.
#[must_use]
pub fn output(payload: &Value, home: &str, own: &str) -> Option<String> {
    let input = payload.get("tool_input")?;
    let path = input
        .get("file_path")
        .or_else(|| input.get("notebook_path"))
        .and_then(Value::as_str)?;
    let (home, own) = (Path::new(home), Path::new(own));
    if resolved(&own.join(path)).is_some_and(|p| allowed(&p, home, own)) {
        return None;
    }
    Some(
        json!({"hookSpecificOutput": {
            "hookEventName": "PreToolUse",
            "permissionDecision": "deny",
            "permissionDecisionReason": REFUSED,
        }})
        .to_string(),
    )
}

/// Whether a write to resolved path `p` stays out of Captain's folder, or is in the run's own part
/// of it. Folders are compared by identity: macOS has several spellings of one path that resolving
/// leaves as they are (`/System/Volumes/Data/…`).
fn allowed(p: &Path, home: &Path, own: &Path) -> bool {
    let id = |d: &Path| d.metadata().ok().map(|m| (m.dev(), m.ino()));
    // No folder of Captain's, nothing of it to change; a path under it is still refused.
    let Some(home_id) = id(home) else {
        return !p.starts_with(home);
    };
    let own_id = id(own).filter(|o| *o != home_id);
    let Some(above) = folders_above(p) else {
        return false;
    };
    !above.contains(&home_id) || own_id.is_some_and(|o| above.contains(&o))
}

/// Device and inode of every folder `p` is in, from the nearest that exists. The way up is `..`,
/// which the file system answers, not the text of the path. `None` when that is not possible.
fn folders_above(p: &Path) -> Option<Vec<(u64, u64)>> {
    // Files named by number have no folder above them in the path.
    if p.starts_with("/.vol") {
        return None;
    }
    let mut dir = p.ancestors().skip(1).find(|d| d.is_dir())?.to_path_buf();
    let mut ids = Vec::new();
    // Deeper than any path the system opens.
    for _ in 0..1024 {
        let meta = dir.metadata().ok()?;
        let here = (meta.dev(), meta.ino());
        if ids.last() == Some(&here) {
            return Some(ids);
        }
        ids.push(here);
        dir.push("..");
    }
    None
}

/// Where a write to `path` lands: links followed, for the part of it that exists. `None` when that
/// cannot be told (a link to nothing, `..` after a missing directory).
fn resolved(path: &Path) -> Option<PathBuf> {
    let mut missing: Vec<OsString> = Vec::new();
    let mut at = path;
    loop {
        if at.symlink_metadata().is_ok() {
            let mut out = at.canonicalize().ok()?;
            out.extend(missing.iter().rev());
            return Some(out);
        }
        match at.components().next_back()? {
            Component::Normal(name) => missing.push(name.to_owned()),
            _ => return None,
        }
        at = at.parent()?;
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn captains_files_and_other_tasks_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let own = home.join("worktrees/a");
        for d in ["worktrees/a/src", "worktrees/b", "runs"] {
            std::fs::create_dir_all(home.join(d)).unwrap();
        }
        std::fs::write(home.join("tokens.json"), "{}").unwrap();
        let link = |to: &Path, name: &str| {
            std::os::unix::fs::symlink(to, own.join(name)).unwrap();
        };
        link(&home.join("tokens.json"), "t");
        link(&home.join("not-yet"), "n");
        link(&home.join("worktrees/b"), "b");
        let refused = |key: &str, p: &str| {
            let payload = json!({"tool_input": {key: p}});
            output(&payload, &home.to_string_lossy(), &own.to_string_lossy()).is_some()
        };
        let under = |p: &str| home.join(p).to_string_lossy().into_owned();
        for p in [
            "tokens.json",
            "new.json",
            "runs/r/x",
            "worktrees/b/x.rs",
            "worktrees/c/x",
        ] {
            assert!(refused("file_path", &under(p)), "{p}");
        }
        for p in [
            "t",
            "n",
            "b/x.rs",
            "../b/x.rs",
            "../../user.key",
            "no/../../b/x",
        ] {
            assert!(refused("file_path", p), "{p}");
        }
        assert!(refused("notebook_path", &under("worktrees/b/n.ipynb")));
        for p in ["src/a.rs", "new/deep/a.rs", "src/../b.rs"] {
            assert!(!refused("file_path", p), "{p}");
        }
        assert!(!refused("file_path", &under("worktrees/a/src/a.rs")));
        let elsewhere = dir.path().join("notes.md");
        assert!(!refused("file_path", &elsewhere.to_string_lossy()));
    }

    #[test]
    fn folders_are_compared_by_identity() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let own = home.join("worktrees/a");
        for d in ["home/worktrees/a/src", "home/worktrees/b", "out"] {
            std::fs::create_dir_all(dir.path().join(d)).unwrap();
        }
        // Not resolved, so its text says nothing about where it leads.
        let other = dir.path().join("out/../home");
        let ok = |p: &Path| allowed(p, &home, &own);
        for p in ["new.json", "worktrees/b/x.rs", "worktrees/c/d/x.rs"] {
            assert!(!ok(&other.join(p)), "{p}");
        }
        assert!(!ok(&own.join("src/../../b/x.rs")));
        assert!(!ok(Path::new("/.vol/1/2")));
        for p in ["worktrees/a/x.rs", "worktrees/a/src/new/x.rs"] {
            assert!(ok(&other.join(p)), "{p}");
        }
        assert!(ok(&dir.path().join("out/x")));
    }
}
