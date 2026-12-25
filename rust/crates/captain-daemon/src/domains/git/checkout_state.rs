//! What the person's own checkout is in, when it cannot take a landing as it is, and the submodules
//! in it once it took one (exploratory MR2 and MR3, 12/23). One card fitted every case, "commit or
//! stash your changes": in a merge with conflicts that put `<<<<<<<` into the default branch, and
//! about a submodule that Captain's own landing had left behind it took the landed work out again.

use std::path::Path;

use super::cmd::{GitOptions, GitPin, git, git_ok_untrimmed};
use super::land::git_in;

/// Files git keeps while an operation waits for the person, and the command that gives it up.
const UNDER_WAY: [(&str, &str, &str); 6] = [
    ("rebase-merge", "a rebase", "rebase --abort"),
    ("rebase-apply/applying", "a git am", "am --abort"),
    ("rebase-apply", "a rebase", "rebase --abort"),
    ("MERGE_HEAD", "a merge", "merge --abort"),
    ("CHERRY_PICK_HEAD", "a cherry-pick", "cherry-pick --abort"),
    ("REVERT_HEAD", "a revert", "revert --abort"),
];

/// What `half_way` says, after the directory.
const IN_THE_MIDDLE: &str = " is in the middle of ";
const UNSOLVED: &str = " has conflicts that are not solved yet in: ";

/// Whether `why`, what stopped a merge, is `half_way`'s.
pub(super) fn is_half_way(why: &str) -> bool {
    why.contains(IN_THE_MIDDLE) || why.contains(UNSOLVED)
}

/// Something the person began in `repo` and that waits for them: nothing can be merged, committed
/// or stashed there in between. `None`: nothing does.
pub(super) async fn half_way(repo: &Path, opts: &GitOptions) -> Option<String> {
    let found = match &opts.pin {
        Some(GitPin::At { git_dir, .. }) => UNDER_WAY
            .iter()
            .find(|(file, _, _)| git_dir.join(file).exists()),
        _ => None,
    };
    let args = ["diff", "--name-only", "--diff-filter=U", "-z"];
    let out = Box::pin(git(repo, &args, opts)).await;
    let mut files: Vec<&str> = out.stdout.split('\0').filter(|f| !f.is_empty()).collect();
    files.dedup();
    let at = repo.display();
    let git = git_in(repo);
    Some(match (found, files.is_empty()) {
        (None, true) => return None,
        (Some((_, what, abort)), true) => format!(
            "{at}{IN_THE_MIDDLE}{what} that is not finished. Finish it, or give it up with `{git} {abort}`, which drops what you solved so far"
        ),
        (Some((_, what, abort)), false) => format!(
            "{at}{IN_THE_MIDDLE}{what} with conflicts in: {}. Solve them and finish it (do not commit the conflict markers), or give it up with `{git} {abort}`, which drops what you solved so far",
            files.join(", ")
        ),
        // A `git stash pop`, which leaves nothing but the files.
        (None, false) => format!(
            "{at}{UNSOLVED}{}. Solve them (do not commit the conflict markers), then commit or stash the result",
            files.join(", ")
        ),
    })
}

/// The submodules that are all that differs in `repo`, each only by the commit it is checked out
/// at. Empty when anything else was changed.
pub(super) async fn only_submodules(repo: &Path, opts: &GitOptions) -> Vec<String> {
    let args = ["status", "--porcelain=v2", "--untracked-files=no", "-z"];
    let out = Box::pin(git(repo, &args, opts)).await;
    let one = |l: &str| {
        let path = l.strip_prefix("1 .M SC.. ")?.splitn(6, ' ').nth(5)?;
        Some(path.to_owned())
    };
    let lines = out.stdout.split('\0').filter(|l| !l.is_empty());
    lines.map(one).collect::<Option<_>>().unwrap_or_default()
}

/// After `repo`'s checkout moved from `prev` to `now`: moves the submodules along that were exactly
/// where `prev` wants them. Git does not do it by itself, and the landed work can need it. Returns
/// what the person has to do about the others, for the task's history.
pub(super) async fn follow(
    repo: &Path,
    prev: &str,
    now: &str,
    opts: &GitOptions,
) -> Option<String> {
    let raw = [
        "diff",
        "--raw",
        "--no-renames",
        "--no-abbrev",
        "-z",
        prev,
        now,
    ];
    let raw = Box::pin(git_ok_untrimmed(repo, &raw, opts)).await.ok()?;
    let mut fields = raw.split('\0');
    let (mut moved, mut left) = (Vec::new(), Vec::new());
    while let (Some(meta), Some(path)) = (fields.next(), fields.next()) {
        let m: Vec<&str> = meta.trim_start_matches(':').split(' ').collect();
        let [from, to, old, ..] = m.as_slice() else {
            continue;
        };
        if *to != "160000" {
            continue;
        }
        if *from != "160000" {
            left.push(path);
        } else if let Some(at) = checked_out(repo, path, opts).await {
            if at == *old {
                moved.push(path);
            } else {
                left.push(path);
            }
        }
    }
    if !moved.is_empty() {
        let network = GitOptions {
            network: true,
            ..opts.clone()
        };
        let mut args = vec!["submodule", "update", "--checkout", "--recursive", "--"];
        args.extend(&moved);
        let r = Box::pin(git(repo, &args, &network)).await;
        if r.code != 0 {
            tracing::warn!(repo = %repo.display(), stderr = r.stderr, "submodules not updated");
            left.extend(&moved);
        }
    }
    (!left.is_empty()).then(|| {
        format!(
            "The submodule(s) {} in {} are not at the commit this work needs yet. To update: {} submodule update --init {}",
            left.join(", "),
            repo.display(),
            git_in(repo),
            left.join(" ")
        )
    })
}

/// The commit the submodule at `path` is checked out at; with `-dirty` when it has changes of its
/// own. `None`: it is where `repo` wants it, or not checked out at all.
async fn checked_out(repo: &Path, path: &str, opts: &GitOptions) -> Option<String> {
    let args = [
        "--literal-pathspecs",
        "diff",
        "--submodule=short",
        "--ignore-submodules=none",
        "--",
        path,
    ];
    let out = Box::pin(git(repo, &args, opts)).await;
    let line = |l: &str| l.strip_prefix("+Subproject commit ").map(str::to_owned);
    out.stdout.lines().find_map(line)
}

#[cfg(test)]
#[path = "checkout_state_tests.rs"]
mod tests;
