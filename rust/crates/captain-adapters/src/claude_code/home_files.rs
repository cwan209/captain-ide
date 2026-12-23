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
const MADE_LATER: [&str; 8] = [
    "web-sessions.json",
    "usage-limit.json",
    "landing-in-flight.json",
    "verify-in-flight.json",
    "pick-in-flight.json",
    "plan-check-in-flight.json",
    "source-news.json",
    "captain",
];

const WORKTREES: &str = "worktrees";

/// Everything in `home` but the run's own directory `own`, without the entries in `named`. Another
/// task's worktree made after this run started is not in it: a path that is closed cannot have an
/// open one inside, so the folder of the worktrees cannot be closed as a whole.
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
    for n in named {
        out.remove(&home.join(n).display().to_string());
    }
    out.into_iter().collect()
}
