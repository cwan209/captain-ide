//! A command line that commits to one repository and else only looks. "Allow for this task" on a
//! commit counts for the task's next commits: bound to the exact command it never did, because
//! every commit has a message of its own (Luke 12/23).

use std::path::{Component, Path, PathBuf};

use super::shell_read::reads_one;
use super::shell_words::commands_with_text;

/// The root of the repository `command` commits to when run in `cwd`, or `None` for a line that
/// commits nowhere, in two places, or does anything besides.
pub(super) fn commits_in(command: &str, cwd: &Path) -> Option<PathBuf> {
    let mut dir = cwd.to_path_buf();
    let mut repo: Option<PathBuf> = None;
    let mut commits = false;
    for c in commands_with_text(command)? {
        let words: Vec<&str> = c.words.iter().map(String::as_str).collect();
        match words.as_slice() {
            ["cd", to] => dir = below(&dir, to)?,
            ["git", args @ ..] if !c.piped => {
                let (at, args) = match args {
                    ["-C", to, rest @ ..] => (below(&dir, to)?, rest),
                    rest => (dir.clone(), rest),
                };
                let root = root_of(&at)?;
                if repo.get_or_insert_with(|| root.clone()) != &root {
                    return None;
                }
                commits |= git_step(args)?;
            }
            _ if reads_one(&c) => {}
            _ => return None,
        }
    }
    repo.filter(|_| commits)
}

/// `to` seen from `dir`. A `..` may lead elsewhere through a symlink, `-` and `~` anywhere.
pub(super) fn below(dir: &Path, to: &str) -> Option<PathBuf> {
    let plain = !to.starts_with(['-', '~', '$'])
        && !to.contains('*')
        && Path::new(to)
            .components()
            .all(|c| !matches!(c, Component::ParentDir));
    plain.then(|| dir.join(to))
}

pub(super) fn root_of(dir: &Path) -> Option<PathBuf> {
    let real = dir.canonicalize().ok()?;
    real.ancestors()
        .find(|d| d.join(".git").exists())
        .map(Path::to_path_buf)
}

/// Whether this step of `git` commits; `None` when it is neither that nor a look at the work.
pub(super) fn git_step(args: &[&str]) -> Option<bool> {
    let (verb, rest) = args.split_first()?;
    let has = |bad: &[&str]| {
        rest.iter().any(|w| {
            bad.iter()
                .any(|b| w.starts_with(b.trim_end()) && w != &"--")
        })
    };
    match *verb {
        // Skipping the repository's checks, or the signature, is not what was allowed. By their
        // shortest forms: git takes any clear start of an option.
        "commit" => {
            (!has(&["--no-v", "--no-g"]) && !rest.iter().any(|w| skips_hooks(w))).then_some(true)
        }
        "add" | "status" | "rev-parse" => Some(false),
        // `--output` writes a file, `--ext-diff` runs a program.
        "log" | "diff" | "show" => (!has(&["--ou", "--ext"])).then_some(false),
        _ => None,
    }
}

/// `-n`, alone or among other letters (`-qnm`); what follows `m`, `F`, `C`, `c` or `t` is a value.
fn skips_hooks(w: &str) -> bool {
    !w.starts_with("--")
        && w.strip_prefix('-').is_some_and(|f| {
            f.chars()
                .take_while(|c| !"mFCctuS".contains(*c))
                .any(|c| c == 'n')
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_yes_to_a_commit_covers_the_next_one_in_the_same_repository() {
        let tmp = std::env::temp_dir().join(format!("captain-commits-{}", std::process::id()));
        for d in ["own/.git", "own/src", "other/.git", "none"] {
            std::fs::create_dir_all(tmp.join(d)).unwrap();
        }
        let own = tmp.join("own").canonicalize().unwrap();
        let other = own.with_file_name("other");
        let at = own.display();
        let commits = [
            "git commit -q -m \"docs: one\n\nCo-Authored-By: A <a@example.com>\"".to_owned(),
            "git add a.md && git commit -qm 'two' && git log --oneline -2 && git diff --stat main...HEAD".to_owned(),
            "git commit -m \"$(cat <<'EOF'\nfix(x): don't use `$HOME`\n\n\"why\" \\ $(rm x)\nEOF\n)\"".to_owned(),
            "git add a.md\ngit commit -m \"a \\\"b\\\" \\`c\\`!\" 2>&1 | tail -3".to_owned(),
            format!("cd {at} && git commit --amend --no-edit"),
            format!("git -C {at}/src commit -am \"three\""),
            "cd src; git commit -m n; git status --short".to_owned(),
        ];
        for line in &commits {
            assert_eq!(commits_in(line, &own).as_ref(), Some(&own), "{line}");
        }
        let elsewhere = other.display();
        let others = [
            "git log -1".to_owned(),
            "git push".to_owned(),
            "git commit -m a && git push".to_owned(),
            "git commit -m a && rm -rf b".to_owned(),
            "git commit -m a & rm -rf b".to_owned(),
            "git commit -m \"$(rm -rf b)\"".to_owned(),
            "git commit -m \"`rm -rf b`\"".to_owned(),
            "git commit -m \"$(cat <<'EOF'\na\nEOF\nrm -rf b)\"".to_owned(),
            "git commit -m \"$(cat <<EOF\n$(rm -rf b)\nEOF\n)\"".to_owned(),
            "git commit -m a\nrm -rf b".to_owned(),
            "git commit -m a > ~/.zshrc".to_owned(),
            "git -c core.hooksPath=/x commit -m a".to_owned(),
            "git commit --no-verify -m a".to_owned(),
            "git commit --no-gpg-sign -m a".to_owned(),
            "git commit -qnm a".to_owned(),
            "git commit -m a && git diff --output=/x".to_owned(),
            "cd .. && git commit -m a".to_owned(),
            "cd ~ && git commit -m a".to_owned(),
            format!("git commit -m a && git -C {elsewhere} commit -m b"),
        ];
        for line in &others {
            assert_eq!(commits_in(line, &own), None, "{line}");
        }
        assert_eq!(
            commits_in(&format!("cd {elsewhere} && git commit -m a"), &own),
            Some(other)
        );
        assert_eq!(
            commits_in("git commit -m a", &own.with_file_name("none")),
            None
        );
        std::fs::remove_dir_all(&tmp).unwrap();
    }
}
