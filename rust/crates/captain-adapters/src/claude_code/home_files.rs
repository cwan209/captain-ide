//! What of Captain's home a worker with the loose sandbox ([`Confine::Personal`]) may not write.
//! The full sandbox opens only the run's own directory, so its list names just what deserves a rule
//! of its own. The loose one opens everything else, and that list alone left the browser sign-ins
//! (whoever adds one is the person after the next daemon start), the notes a restart goes on from
//! and the worktrees of other tasks open to any command (12/23).
//!
//! [`Confine::Personal`]: crate::types::Confine::Personal

use std::collections::BTreeSet;
use std::path::Path;

/// Files the daemon may only make once the run has started.
const MADE_LATER: [&str; 11] = [
    "web-sessions.json",
    "usage-limit.json",
    "landing-in-flight.json",
    "verify-in-flight.json",
    "pick-in-flight.json",
    "plan-check-in-flight.json",
    "source-news.json",
    "left-in-safe-mode.json",
    "git-in-progress",
    // Uncommitted work the daemon put aside.
    "kept-files",
    "captain",
];

const WORKTREES: &str = "worktrees";

/// What names in the folder of the worktrees are made of (`t_<hex>`, `t_<hex>-try-1`).
const NAME_CHARS: &str = "0123456789_abcdefghijklmnopqrstuvwxyz-";

/// Patterns for every worktree but `own`, those made after this run started included. The folder
/// cannot be closed as a whole, because a closed path cannot have an open one inside, and Claude's
/// patterns have no "not": so one for each letter in which another name can differ first, and one
/// for the names that go on after `own`.
fn other_worktrees(worktrees: &Path, own: &str) -> Vec<String> {
    let base = worktrees.display().to_string();
    let plain = !base.contains(['*', '?', '[', ']']);
    if !plain || own.is_empty() || !own.chars().all(|c| NAME_CHARS.contains(c)) {
        return Vec::new();
    }
    let mut out = vec![format!("{base}/{own}?*")];
    for (i, c) in own.char_indices() {
        let others: String = NAME_CHARS.chars().filter(|o| *o != c).collect();
        let same = own.get(..i).unwrap_or_default();
        out.push(format!("{base}/{same}[{others}]*"));
    }
    out
}

/// Everything in `home` but the run's own directory `own`, without the entries in `named`.
pub fn not_its_own(home: &Path, own: &Path, named: &[&str]) -> Vec<String> {
    let mut out: BTreeSet<String> = MADE_LATER
        .iter()
        .map(|f| home.join(f).display().to_string())
        .collect();
    for dir in [home.to_path_buf(), home.join(WORKTREES)] {
        for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let path = e.path();
            // The daemon's socket: every `capi` command of the run connects to it.
            let plain = e.file_type().is_ok_and(|t| t.is_file() || t.is_dir());
            let folder = path == home.join(WORKTREES);
            if plain && !folder && !own.starts_with(&path) {
                out.insert(path.display().to_string());
            }
        }
    }
    let worktrees = home.join(WORKTREES);
    match own.strip_prefix(&worktrees).map(|p| p.iter().next()) {
        Ok(Some(name)) => out.extend(other_worktrees(&worktrees, &name.to_string_lossy())),
        Ok(None) => {}
        // It works elsewhere: nothing in there is its own.
        Err(_) => {
            out.insert(worktrees.display().to_string());
        }
    }
    for n in named {
        out.remove(&home.join(n).display().to_string());
    }
    out.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// As Claude's sandbox reads these patterns: `[…]` is a set, `?` one character, `*` any number.
    fn matches(pattern: &str, name: &str) -> bool {
        let Some(p) = pattern.chars().next() else {
            return name.is_empty();
        };
        let rest = &pattern[p.len_utf8()..];
        let after = |n: &str| n.chars().next().map(|c| n[c.len_utf8()..].to_owned());
        match p {
            '*' => (0..=name.len()).any(|i| matches(rest, &name[i..])),
            '?' => after(name).is_some_and(|n| matches(rest, &n)),
            '[' => {
                let (set, rest) = rest.split_once(']').unwrap();
                name.starts_with(|c| set.contains(c)) && matches(rest, &after(name).unwrap())
            }
            _ => name.strip_prefix(p).is_some_and(|n| matches(rest, n)),
        }
    }

    #[test]
    fn a_task_made_later_is_closed_and_its_own_is_not() {
        let own = "t_01a2908e76dc72f4808632878dd680cf";
        let list = other_worktrees(Path::new("/h/worktrees"), own);
        let closed = |n: &str| {
            list.iter()
                .any(|p| matches(p, &format!("/h/worktrees/{n}")))
        };
        assert!(!closed(own));
        for other in [
            "t_01a2908e76dc72f4808632878dd680ce",
            "t_11a2908e76dc72f4808632878dd680cf",
            "t_01a2908e76dc72f4808632878dd680cf-try-1",
            "kept",
        ] {
            assert!(closed(other), "{other}");
        }
    }

    #[test]
    fn a_run_that_works_elsewhere_has_no_worktree_of_its_own() {
        let list = not_its_own(Path::new("/h"), Path::new("/elsewhere/x"), &[]);
        assert!(list.contains(&"/h/worktrees".to_owned()));
        let list = not_its_own(Path::new("/h"), Path::new("/h/worktrees/t_a"), &[]);
        assert!(!list.contains(&"/h/worktrees".to_owned()));
    }
}
