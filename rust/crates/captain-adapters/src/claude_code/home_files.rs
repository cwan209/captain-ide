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

/// [`NAME_CHARS`] without `c`, as the members of a set. In ranges: macOS refuses the whole profile,
/// and with it every command of the run, for a set of that many single letters. The `-` is the first:
/// as the last, after a single letter, macOS read on to the next `]` and closed the run's own
/// worktree too (Mac mini 12/23).
fn all_but(c: char) -> String {
    let mut out = String::from(if c == '-' { "" } else { "-" });
    for (from, to) in [('0', '9'), ('a', 'z')] {
        let before = char::from_u32(u32::from(c).wrapping_sub(1)).unwrap_or(c);
        let after = char::from_u32(u32::from(c) + 1).unwrap_or(c);
        let parts = if (from..=to).contains(&c) {
            [(from, before), (after, to)]
        } else {
            [(from, to), (to, from)]
        };
        for (a, b) in parts {
            if a == b {
                out.push(a);
            } else if a < b {
                out.extend([a, '-', b]);
            }
        }
    }
    if c != '_' {
        out.push('_');
    }
    out
}

/// Patterns for every entry of `dir` (the worktrees, the runs' temporary directories) but `own`,
/// those made after this run started included. The folder
/// cannot be closed as a whole, because a closed path cannot have an open one inside, and Claude's
/// patterns have no "not": so one for each letter in which another name can differ first, and one
/// for the names that go on after `own`.
pub fn all_but_own(dir: &Path, own: &str) -> Vec<String> {
    let base = dir.display().to_string();
    let plain = !base.contains(['*', '?', '[', ']']);
    if !plain || own.is_empty() || !own.chars().all(|c| NAME_CHARS.contains(c)) {
        return Vec::new();
    }
    let mut out = vec![format!("{base}/{own}?*")];
    for (i, c) in own.char_indices() {
        let same = own.get(..i).unwrap_or_default();
        out.push(format!("{base}/{same}[{}]*", all_but(c)));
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
        Ok(Some(name)) => out.extend(all_but_own(&worktrees, &name.to_string_lossy())),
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
                name.starts_with(|c| in_set(set, c)) && matches(rest, &after(name).unwrap())
            }
            _ => name.strip_prefix(p).is_some_and(|n| matches(rest, n)),
        }
    }

    fn in_set(set: &str, c: char) -> bool {
        let s: Vec<char> = set.chars().collect();
        let mut i = 0;
        while i < s.len() {
            let range = s.get(i + 1) == Some(&'-') && i + 2 < s.len();
            let to = if range { s[i + 2] } else { s[i] };
            if (s[i]..=to).contains(&c) {
                return true;
            }
            i += if range { 3 } else { 1 };
        }
        false
    }

    #[test]
    fn a_set_holds_every_letter_but_one_in_few_members() {
        for c in NAME_CHARS.chars() {
            let set = all_but(c);
            for o in NAME_CHARS.chars() {
                assert_eq!(in_set(&set, o), o != c, "{set} {o}");
            }
            assert!(set.len() <= 12, "{set}");
            assert!(!in_set(&set, '/'), "{set}");
        }
    }

    #[test]
    fn a_task_made_later_is_closed_and_its_own_is_not() {
        let own = "t_01a2908e76dc72f4808632878dd680cf";
        let list = all_but_own(Path::new("/h/worktrees"), own);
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

    /// macOS reads a set in its own way, so ask it: the patterns as Claude's sandbox writes them
    /// into its profile, and a real write.
    #[cfg(target_os = "macos")]
    #[test]
    fn macos_closes_every_worktree_but_its_own() {
        use std::fmt::Write as _;

        let dir = std::env::temp_dir().join(format!("captain-worktrees-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let dir = std::fs::canonicalize(&dir).unwrap();
        let own_names = [
            "t_01a2908e76dc72f4808632878dd680cf",
            "t_019b1c2e8f4a7c3d9e0f112233445566",
            "t_01a2a1a0bb19f7e3a5d4c6b8f0e9d7c2-try-1",
        ];
        for own in own_names {
            let mut profile = String::from("(version 1)\n(allow default)\n");
            for p in all_but_own(&dir, own) {
                let re = p
                    .replace('.', "\\.")
                    .replace('?', "[^/]")
                    .replace('*', "[^/]*");
                writeln!(profile, "(deny file-write* (regex #\"^{re}(/.*)?$\"))").unwrap();
            }
            let writes = |name: &str| {
                std::fs::create_dir_all(dir.join(name)).unwrap();
                let file = dir.join(name).join("x");
                let _ = std::fs::remove_file(&file);
                let out = std::process::Command::new("/usr/bin/sandbox-exec")
                    .args(["-p", &profile, "/usr/bin/touch"])
                    .arg(&file)
                    .output()
                    .unwrap();
                assert_ne!(out.status.code(), Some(71), "{out:?}");
                file.exists()
            };
            assert!(writes(own), "{own}");
            let mut others = vec![format!("{own}-try-2"), "zz".to_owned()];
            for (i, c) in own.char_indices() {
                let other = if c == '7' { 'e' } else { '7' };
                others.push(format!("{}{other}{}", &own[..i], &own[i + 1..]));
            }
            for other in others {
                assert!(!writes(&other), "{own}: {other}");
            }
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
