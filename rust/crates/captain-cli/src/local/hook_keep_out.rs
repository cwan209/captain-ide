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

const ASKS: &str = "One of the person's own files: they decide.";

/// The refusal for `payload`, a question to the person when it changes one of `ask` (files or
/// folders of theirs), or `None` to leave the call to Claude's own rules.
/// `tmp` is the run's own temporary directory; what lies beside it is other runs'.
#[must_use]
pub fn output(
    payload: &Value,
    home: &str,
    own: &str,
    tmp: Option<&str>,
    ask: &[String],
) -> Option<String> {
    let input = payload.get("tool_input")?;
    let path = input
        .get("file_path")
        .or_else(|| input.get("notebook_path"))
        .and_then(Value::as_str)?;
    let (home, own) = (Path::new(home), Path::new(own));
    let target = resolved(&own.join(path)).filter(|p| {
        allowed(p, home, own)
            && tmp
                .map(Path::new)
                .and_then(|t| Some((t.parent()?, t)))
                .is_none_or(|(all, mine)| allowed(p, all, mine))
    });
    let (decision, reason) = match target {
        None => ("deny", REFUSED),
        Some(p) if ask.iter().any(|a| is_or_is_in(&p, Path::new(a))) => ("ask", ASKS),
        Some(_) => return None,
    };
    Some(
        json!({"hookSpecificOutput": {
            "hookEventName": "PreToolUse",
            "permissionDecision": decision,
            "permissionDecisionReason": reason,
        }})
        .to_string(),
    )
}

/// Whether resolved path `p` is `listed` or below it, by identity and by name. The name alone says
/// it for what does not exist yet, in any case: macOS takes `.ZSHRC` for `.zshrc`.
fn is_or_is_in(p: &Path, listed: &Path) -> bool {
    let id = |d: &Path| d.metadata().ok().map(|m| (m.dev(), m.ino()));
    if let Some(l) = id(listed)
        && (id(p) == Some(l) || folders_above(p).is_some_and(|above| above.contains(&l)))
    {
        return true;
    }
    let lower = |p: &Path| PathBuf::from(p.to_string_lossy().to_lowercase());
    resolved(listed).is_some_and(|l| lower(p).starts_with(lower(&l)))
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
        let tmp = dir.path().join("tmp");
        std::fs::create_dir_all(tmp.join("mine")).unwrap();
        link(&tmp.join("other"), "o");
        let refused = |key: &str, p: &str| {
            let payload = json!({"tool_input": {key: p}});
            output(
                &payload,
                &home.to_string_lossy(),
                &own.to_string_lossy(),
                Some(&tmp.join("mine").to_string_lossy()),
                &[],
            )
            .is_some()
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
        for (p, no) in [("mine/s/x", false), ("other/x", true), ("x", true)] {
            assert_eq!(
                refused("file_path", &tmp.join(p).to_string_lossy()),
                no,
                "{p}"
            );
        }
        assert!(refused("file_path", "o/x"));
        let elsewhere = dir.path().join("notes.md");
        assert!(!refused("file_path", &elsewhere.to_string_lossy()));
    }

    #[test]
    fn the_persons_own_files_are_asked_about() {
        let dir = tempfile::tempdir().unwrap();
        let at = |p: &str| dir.path().join(p);
        let own = at("captain/worktrees/a");
        for d in ["captain/worktrees/a", "captain/runs", "me/.ssh", "me/work"] {
            std::fs::create_dir_all(at(d)).unwrap();
        }
        std::fs::write(at("me/.zshrc"), "").unwrap();
        std::os::unix::fs::symlink(at("me/.zshrc"), own.join("rc")).unwrap();
        std::fs::hard_link(at("me/.zshrc"), own.join("hard")).unwrap();
        let ask = [".zshrc", ".bashrc", ".ssh"].map(|f| at("me").join(f).display().to_string());
        let says = |p: &Path| {
            let payload = json!({"tool_input": {"file_path": p}});
            let home = at("captain").display().to_string();
            output(&payload, &home, &own.display().to_string(), None, &ask).map(|o| {
                let v: Value = serde_json::from_str(&o).unwrap();
                v["hookSpecificOutput"]["permissionDecision"]
                    .as_str()
                    .unwrap()
                    .to_owned()
            })
        };
        for p in [
            at("me/.zshrc"),
            at("me/.bashrc"),
            at("me/.BASHRC"),
            at("me/.ssh/config"),
            at("me/.ssh/new/key"),
            own.join("rc"),
            own.join("hard"),
        ] {
            assert_eq!(says(&p).as_deref(), Some("ask"), "{}", p.display());
        }
        for p in [at("me/work/x"), at("me/.zshrc.bak"), own.join("x")] {
            assert_eq!(says(&p), None, "{}", p.display());
        }
        assert_eq!(says(&at("captain/runs/x")).as_deref(), Some("deny"));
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
