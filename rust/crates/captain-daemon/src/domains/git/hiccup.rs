//! A git that could not look is not a git that said no. Callers read a failed `rev-parse` as "there
//! is no such branch" or "this is not a worktree", so a machine short of memory or files for one
//! moment ended in a card that asked the person to move a good worktree away (exploratory MR44,
//! 12/23). A command that only reads is asked again when it was the machine that failed.

use std::path::Path;
use std::time::Duration;

use captain_protocol::{CaptainError, ErrorCode};

use super::cmd::command_of;
use crate::domains::proc::{self, Output};

/// How long to wait before each new try.
pub(super) const PAUSES: [Duration; 3] = [
    Duration::from_millis(200),
    Duration::from_secs(1),
    Duration::from_secs(3),
];

/// Commands that change nothing, so that running one twice is safe.
const READERS: [&str; 18] = [
    "cat-file",
    "check-attr",
    "check-ignore",
    "diff",
    "diff-index",
    "diff-tree",
    "for-each-ref",
    "hash-object",
    "log",
    "ls-files",
    "ls-tree",
    "merge-base",
    "merge-tree",
    "rev-list",
    "rev-parse",
    "show",
    "status",
    "var",
];

/// How the system says that it could not, in lower case. An answer about the repository has none
/// of these.
const MACHINE: [&str; 15] = [
    "input/output error",
    "cannot allocate memory",
    "out of memory",
    "too many open files",
    "resource temporarily unavailable",
    "resource deadlock avoided",
    "interrupted system call",
    "unable to create thread",
    "mmap failed",
    // A full disk: git names the file and often not the reason.
    "no space left on device",
    "disk quota exceeded",
    "couldn't write '",
    "unable to write",
    "write error",
    // A lock, mostly of a git that was killed. Git says which file to remove; Captain does not.
    "another git process seems to be running",
];

pub(super) fn only_reads(args: &[&str]) -> bool {
    match command_of(args) {
        // Without one of these the same command writes.
        "config" => args.iter().any(|a| a.starts_with("--get")),
        "symbolic-ref" => args.contains(&"--quiet") || args.contains(&"--short"),
        c => READERS.contains(&c),
    }
}

/// The machine failed, not the question. A timeout counts: the first look at a large repository
/// reads it from the disk, the next finds it in memory.
pub(super) fn is_hiccup(cwd: &Path, out: &Output) -> bool {
    if out.code == 0 {
        return false;
    }
    let said = out.stderr.to_lowercase();
    out.timed_out
        || out.code > proc::KILLED_BY
        || (out.code == proc::NOT_STARTED && cwd.is_dir() && !said.contains("not installed"))
        || MACHINE.iter().any(|w| said.contains(w))
}

/// An error, in place of an answer nobody got, for a caller that acts on the answer.
pub(super) fn looked(cwd: &Path, out: &Output) -> Result<(), CaptainError> {
    if !is_hiccup(cwd, out) {
        return Ok(());
    }
    let why = match out.stderr.trim() {
        "" => format!("git was killed ({})", out.code),
        why => why.to_owned(),
    };
    let what = format!("git could not work in {}: {why}", cwd.display());
    Err(CaptainError::new(ErrorCode::Internal, what)
        .with_hint("nothing is wrong with the files there; the machine is short of something"))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::domains::git::cmd::{GitOptions, git};

    fn out(code: i32, stderr: &str) -> Output {
        Output {
            code,
            stdout: String::new(),
            stderr: stderr.into(),
            timed_out: false,
            left_running: false,
        }
    }

    #[test]
    fn an_answer_is_no_hiccup() {
        let here = tempfile::tempdir().unwrap();
        let p = here.path();
        assert!(!is_hiccup(p, &out(0, "warning: out of memory")));
        assert!(!is_hiccup(p, &out(1, "")));
        assert!(!is_hiccup(p, &out(128, "fatal: not a git repository")));
        assert!(!is_hiccup(p, &out(127, "git is not installed, or not on")));
        assert!(!is_hiccup(&p.join("gone"), &out(127, "No such file")));
    }

    #[test]
    fn a_machine_that_failed_is() {
        let here = tempfile::tempdir().unwrap();
        let p = here.path();
        assert!(is_hiccup(p, &out(128, "fatal: mmap failed: Bad address")));
        assert!(is_hiccup(p, &out(127, "Too many open files (os error 24)")));
        assert!(is_hiccup(p, &out(proc::KILLED_BY + 9, "")));
        let full = "fatal: cannot update ref 'ORIG_HEAD': couldn't write '/r/.git/ORIG_HEAD.lock'";
        assert!(is_hiccup(p, &out(128, full)));
    }

    /// A `git` that fails as a machine does until it was called `times` times.
    fn flaky(dir: &Path, times: u32) -> GitOptions {
        use std::os::unix::fs::PermissionsExt;
        let bin = dir.join("git");
        let script = format!(
            "#!/bin/sh\necho x >> {0}/calls\n[ $(wc -l < {0}/calls) -gt {times} ] && echo yes && exit 0\necho 'fatal: Input/output error' >&2\nexit 128\n",
            dir.display()
        );
        std::fs::write(&bin, script).unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        let path = format!("{}:/usr/bin:/bin", dir.display());
        GitOptions {
            env: Some(BTreeMap::from([("PATH".to_owned(), path)])),
            ..GitOptions::default()
        }
    }

    #[tokio::test]
    async fn a_question_is_asked_again_and_a_change_is_not() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path();
        let opts = flaky(p, 1);
        assert_eq!(git(p, &["rev-parse", "HEAD"], &opts).await.stdout, "yes\n");
        std::fs::remove_file(p.join("calls")).unwrap();
        assert_eq!(git(p, &["push", "origin"], &opts).await.code, 128);
        assert_eq!(std::fs::read_to_string(p.join("calls")).unwrap(), "x\n");
    }

    #[test]
    fn only_a_command_that_changes_nothing_runs_twice() {
        assert!(only_reads(&["-c", "a=b", "rev-parse", "HEAD"]));
        assert!(only_reads(&["config", "--get", "x"]));
        assert!(only_reads(&["symbolic-ref", "--quiet", "HEAD"]));
        assert!(!only_reads(&["config", "x", "y"]));
        assert!(!only_reads(&["commit", "-m", "status"]));
        assert!(!only_reads(&["push"]));
    }
}
