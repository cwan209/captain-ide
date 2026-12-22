//! `capi hook PreToolUse --keep-out <captain home> <own directory>`: Captain's own files, and the
//! files of other tasks under its folder, are not an agent's to change. The sandbox holds this for
//! Bash; Claude's file tools do not run in it, and a deny rule cannot leave the run's own worktree
//! open, so this hook decides for them.

use std::ffi::OsString;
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
    if resolved(&own.join(path)).is_some_and(|p| {
        let real = |d: &Path| d.canonicalize().unwrap_or_else(|_| d.to_path_buf());
        !p.starts_with(real(home)) || (p.starts_with(real(own)) && real(own) != real(home))
    }) {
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
}
