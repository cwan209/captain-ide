//! Running git and gh. Agents can write to every worktree, so nothing in a repository may make git
//! execute code for the daemon: hooks and fsmonitor are off, the system config is not read, and
//! neither tool ever prompts (§22.5). `gh` uses the person's own login (§14.2), never a token
//! Captain stores.
//!
//! An agent can also write its worktree's `.git` file and the `commondir` files in the common git
//! directory, which tell git where the repository (and so its config) is. A call that runs in a
//! task's worktree or repository is therefore pinned ([`GitPin`]) to directories the daemon derived
//! from what it recorded, so git never reads those files.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use captain_protocol::{CaptainError, ErrorCode};

use super::hiccup;
use crate::domains::proc::{self, Output, Spec};

/// For every fetch in the person's repository: `git pull` reads `FETCH_HEAD` after its own fetch, so a
/// branch another fetch noted there meanwhile was merged into theirs too.
pub const NOT_THEIRS: &str = "--no-write-fetch-head";

/// Everything config can make git run, off. Pinning already makes the config the person's own,
/// which the sandbox keeps agents out of; these hold even when it is not (an unpinned discovery
/// call, a repository the person keeps somewhere agents can write).
///
/// And no colours: with the person's `color.diff = always` the codes stood in what is read here, so
/// submodules did not follow the work that had landed. `log.showSignature` puts lines of its own
/// between those of a `log --format`. `diff.noprefix` leaves out the `b/` a patch is read by, and
/// `status.showUntrackedFiles = no` hides the build output to clear (exploratory tests, 12/26).
const SAFE: [&str; 30] = [
    "-c",
    "core.hooksPath=/dev/null",
    "-c",
    "core.fsmonitor=false",
    "-c",
    "commit.gpgsign=false",
    "-c",
    "tag.gpgsign=false",
    "-c",
    "core.editor=true",
    "-c",
    "core.pager=cat",
    "-c",
    "protocol.ext.allow=never",
    "-c",
    "color.ui=false",
    "-c",
    "color.diff=false",
    "-c",
    "color.status=false",
    "-c",
    "color.branch=false",
    "-c",
    "log.showSignature=false",
    "-c",
    "diff.noprefix=false",
    "-c",
    "diff.mnemonicPrefix=false",
    "-c",
    "status.showUntrackedFiles=normal",
];
/// Added unless the call talks to a remote with the person's own ssh and credential setup (a
/// push): there they must stay, and the pin is what keeps them the person's.
const OFFLINE: [&str; 6] = [
    "-c",
    "core.sshCommand=ssh",
    "-c",
    "credential.helper=",
    "-c",
    "core.askPass=",
];
/// For calls that only read: one that takes longer hangs, or has a cold disk under it.
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);
/// What such a call gets when it is asked again.
const SECOND_TIMEOUT: Duration = Duration::from_secs(120);
/// Talking to a remote: a first push of a large branch, or a login that waits for a person.
const NETWORK_TIMEOUT: Duration = Duration::from_secs(300);
/// Writing files takes as long as the repository is large and its filters are slow (Git LFS
/// downloads during a checkout), and a git cut off in the middle leaves half of them (exploratory
/// G16, 12/22). So this is only for a git that hangs for good. `CAPTAIN_GIT_WRITE_TIMEOUT_S`
/// changes it.
const WRITE_TIMEOUT: Duration = Duration::from_secs(1800);
/// How long an interrupted git gets to drop its lock and what it half made.
const GRACE: Duration = Duration::from_secs(20);
/// The commands that write files or the index.
const WRITERS: [&str; 10] = [
    "add",
    "checkout",
    "checkout-index",
    "commit",
    "merge",
    "read-tree",
    "reset",
    "restore",
    "switch",
    "worktree",
];

/// The command in git's arguments, past its own options.
pub(super) fn command_of<'a>(args: &[&'a str]) -> &'a str {
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match *a {
            "-c" | "-C" => {
                it.next();
            }
            a if a.starts_with('-') => {}
            a => return a,
        }
    }
    ""
}

fn timeout_for(args: &[&str], opts: &GitOptions, env: &BTreeMap<String, String>) -> Duration {
    if let Some(t) = opts.timeout {
        return t;
    }
    if WRITERS.contains(&command_of(args)) {
        return env
            .get("CAPTAIN_GIT_WRITE_TIMEOUT_S")
            .and_then(|s| s.parse().ok())
            .map_or(WRITE_TIMEOUT, Duration::from_secs);
    }
    if opts.network {
        NETWORK_TIMEOUT
    } else {
        DEFAULT_TIMEOUT
    }
}

/// Where git finds the repository for one call, from the daemon's records rather than from the
/// directory it runs in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GitPin {
    /// `--git-dir`, `--work-tree` and `GIT_COMMON_DIR`: git then reads neither a `.git` file nor
    /// a `commondir` file, the two an agent can rewrite to hand git a config of its own.
    At {
        git_dir: PathBuf,
        work_tree: Option<PathBuf>,
        common_dir: PathBuf,
    },
    /// A task directory whose repository could not be pinned: git does not run there at all.
    Refused(String),
}

/// Exit code of a call refused for want of a pin (git's own for "not a repository").
pub const REFUSED: i32 = 128;

#[derive(Debug, Clone, Default)]
pub struct GitOptions {
    /// Environment of the daemon's host (`None`: the daemon's own); HOME is needed for the
    /// person's global identity.
    pub env: Option<BTreeMap<String, String>>,
    pub timeout: Option<Duration>,
    /// `None` lets git discover the repository from the cwd: only for finding out whether a
    /// directory the person named is a repository at all.
    pub pin: Option<GitPin>,
    /// The call pushes to or fetches from a remote with the person's ssh and credential helpers.
    pub network: bool,
    /// An index file other than the worktree's own, to stage into without changing it.
    pub index: Option<PathBuf>,
    /// Parents that commits count as having, for this call only (git's `info/grafts` format).
    pub grafts: Option<PathBuf>,
    /// Gets git's pid (see [`Spec::pid_file`]).
    pub pid_file: Option<PathBuf>,
    /// The repository's config may be an agent's: no remote is contacted, whatever it says.
    pub no_transport: bool,
}

/// Arguments every daemon git call starts with; public for the test that pins them.
#[must_use]
pub fn safe_args(args: &[&str]) -> Vec<String> {
    SAFE.iter()
        .chain(OFFLINE.iter())
        .chain(args)
        .map(|s| (*s).to_owned())
        .collect()
}

fn full_args(args: &[&str], opts: &GitOptions) -> Vec<String> {
    let mut out: Vec<String> = SAFE.iter().map(|s| (*s).to_owned()).collect();
    if !opts.network {
        out.extend(OFFLINE.iter().map(|s| (*s).to_owned()));
    }
    if let Some(GitPin::At {
        git_dir, work_tree, ..
    }) = &opts.pin
    {
        out.push(format!("--git-dir={}", git_dir.display()));
        if let Some(w) = work_tree {
            out.push(format!("--work-tree={}", w.display()));
        }
    }
    out.extend(args.iter().map(|s| (*s).to_owned()));
    out
}

fn git_env(opts: &GitOptions) -> BTreeMap<String, String> {
    let mut env: BTreeMap<String, String> = opts
        .env
        .clone()
        .unwrap_or_else(proc::host_env)
        .into_iter()
        // A caller's GIT_DIR or GIT_WORK_TREE would point every command at another repository.
        .filter(|(k, _)| !k.starts_with("GIT_"))
        .collect();
    env.insert("GIT_CONFIG_NOSYSTEM".into(), "1".into());
    env.insert("GIT_TERMINAL_PROMPT".into(), "0".into());
    env.insert("GIT_OPTIONAL_LOCKS".into(), "0".into());
    // Captain reads what git says, in English, whatever language the person's shell has.
    env.insert("LANGUAGE".into(), "en".into());
    // Set after the GIT_* filter above: git then ignores every `commondir` file, which agents
    // can write (only hooks/ and config are denied to them in the common directory).
    if let Some(GitPin::At { common_dir, .. }) = &opts.pin {
        env.insert(
            "GIT_COMMON_DIR".into(),
            common_dir.to_string_lossy().into_owned(),
        );
    }
    if opts.no_transport {
        // A list of the allowed ones, over any `protocol.*.allow`; no protocol has this name.
        env.insert("GIT_ALLOW_PROTOCOL".into(), "none".into());
    }
    if let Some(index) = &opts.index {
        env.insert(
            "GIT_INDEX_FILE".into(),
            index.to_string_lossy().into_owned(),
        );
    }
    if let Some(grafts) = &opts.grafts {
        env.insert(
            "GIT_GRAFT_FILE".into(),
            grafts.to_string_lossy().into_owned(),
        );
    }
    env
}

/// The command that makes what was moved to `new` findable at `old` again.
pub(super) fn link_back(new: &str, old: &Path) -> String {
    format!("ln -s {new} '{}'", old.display())
}

pub async fn git(cwd: &Path, args: &[&str], opts: &GitOptions) -> Output {
    if let Some(GitPin::Refused(why)) = &opts.pin {
        return Output {
            code: REFUSED,
            stdout: String::new(),
            stderr: format!("refused to run git in {}: {why}", cwd.display()),
            timed_out: false,
            left_running: false,
        };
    }
    let env = git_env(opts);
    let timeout = timeout_for(args, opts, &env);
    let started = std::time::Instant::now();
    let once = |timeout| {
        proc::run(Spec {
            program: "git",
            args: full_args(args, opts),
            cwd: Some(cwd),
            env: env.clone(),
            stdin: None,
            timeout,
            tail: 0,
            grace: Some(GRACE),
            linger: None,
            pid_file: opts.pid_file.as_deref(),
            pid: None,
            said: None,
        })
    };
    let mut out = once(timeout).await;
    if hiccup::only_reads(args) {
        for pause in hiccup::PAUSES {
            if !hiccup::is_hiccup(cwd, &out) {
                break;
            }
            let (command, code, stderr) = (command_of(args), out.code, out.stderr.trim());
            tracing::warn!(cwd = %cwd.display(), command, code, stderr, "git could not look; asking again");
            tokio::time::sleep(pause).await;
            let slow = out.timed_out && opts.timeout.is_none();
            out = once(if slow { SECOND_TIMEOUT } else { timeout }).await;
            if out.timed_out {
                break;
            }
        }
    }
    // "No such file or directory" would read as if git were missing.
    if out.code == proc::NOT_STARTED && !cwd.is_dir() {
        out.stderr = format!("the folder {} is not there", cwd.display());
        // A worktree is Captain's own: nobody moves one.
        if !cwd.components().any(|c| c.as_os_str() == "worktrees") {
            let link = link_back("<where it is now>", cwd);
            out.stderr
                .push_str(". If you moved it, a link at the old place is enough: ");
            out.stderr.push_str(&link);
        }
    }
    let took = started.elapsed();
    if took > DEFAULT_TIMEOUT {
        tracing::warn!(
            cwd = %cwd.display(),
            command = command_of(args),
            seconds = took.as_secs(),
            timed_out = out.timed_out,
            "slow git command"
        );
    }
    out
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("git {} failed ({}): {}", .args.join(" "), .output.code, .output.stderr.trim())]
pub struct GitError {
    pub args: Vec<String>,
    pub output: Output,
}

impl From<GitError> for CaptainError {
    fn from(e: GitError) -> Self {
        Self::new(ErrorCode::Internal, e.to_string())
    }
}

/// git, failing on a non-zero exit; returns trimmed stdout.
pub async fn git_ok(cwd: &Path, args: &[&str], opts: &GitOptions) -> Result<String, GitError> {
    Ok(git_ok_untrimmed(cwd, args, opts).await?.trim().to_owned())
}

/// [`git_ok`] with stdout as git wrote it: for output whose whitespace is content (a patch).
pub async fn git_ok_untrimmed(
    cwd: &Path,
    args: &[&str],
    opts: &GitOptions,
) -> Result<String, GitError> {
    let out = git(cwd, args, opts).await;
    if out.code != 0 {
        return Err(GitError {
            args: args.iter().map(|s| (*s).to_owned()).collect(),
            output: out,
        });
    }
    Ok(out.stdout)
}

#[derive(Debug, Clone, Default)]
pub struct GhOptions<'a> {
    /// Request body on stdin (`gh api graphql --input -`).
    pub input: Option<&'a str>,
    pub env: Option<BTreeMap<String, String>>,
    pub timeout: Option<Duration>,
    /// `gh pr` commands act on the repository this directory is in.
    pub cwd: Option<&'a Path>,
    /// gh runs git itself in `cwd`: pinned and made safe like the daemon's own calls.
    pub git_pin: Option<GitPin>,
    /// Which repository, when `cwd` leaves it open (`GH_REPO`).
    pub repo: Option<String>,
}

/// The environment gh's own git calls see: the pin, and [`SAFE`] as `GIT_CONFIG_*` entries.
fn pin_gh_env(env: &mut BTreeMap<String, String>, pin: &GitPin) {
    let GitPin::At {
        git_dir,
        work_tree,
        common_dir,
    } = pin
    else {
        return;
    };
    env.retain(|k, _| !k.starts_with("GIT_"));
    env.insert("GIT_DIR".into(), git_dir.to_string_lossy().into_owned());
    if let Some(w) = work_tree {
        env.insert("GIT_WORK_TREE".into(), w.to_string_lossy().into_owned());
    }
    env.insert(
        "GIT_COMMON_DIR".into(),
        common_dir.to_string_lossy().into_owned(),
    );
    env.insert("GIT_CONFIG_NOSYSTEM".into(), "1".into());
    env.insert("GIT_TERMINAL_PROMPT".into(), "0".into());
    let pairs: Vec<(&str, &str)> = SAFE
        .iter()
        .filter(|a| **a != "-c")
        .filter_map(|kv| kv.split_once('='))
        .collect();
    env.insert("GIT_CONFIG_COUNT".into(), pairs.len().to_string());
    for (i, (k, v)) in pairs.into_iter().enumerate() {
        env.insert(format!("GIT_CONFIG_KEY_{i}"), k.to_owned());
        env.insert(format!("GIT_CONFIG_VALUE_{i}"), v.to_owned());
    }
}

pub async fn run_gh(args: &[&str], opts: &GhOptions<'_>) -> Output {
    let mut env = opts.env.clone().unwrap_or_else(proc::host_env);
    // Never prompt, never page, never open a browser from a background daemon.
    env.insert("GH_PROMPT_DISABLED".into(), "1".into());
    env.insert("GH_NO_UPDATE_NOTIFIER".into(), "1".into());
    env.insert("GH_PAGER".into(), "cat".into());
    if let Some(pin) = &opts.git_pin {
        pin_gh_env(&mut env, pin);
    }
    if let Some(repo) = &opts.repo {
        env.insert("GH_REPO".into(), repo.clone());
    }
    proc::run(Spec {
        program: "gh",
        args: args.iter().map(|s| (*s).to_owned()).collect(),
        cwd: opts.cwd,
        env,
        stdin: Some(opts.input.unwrap_or("")),
        timeout: opts.timeout.unwrap_or(DEFAULT_TIMEOUT),
        ..Spec::default()
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn safe_args_come_first() {
        assert_eq!(
            safe_args(&["status"]),
            [
                "-c",
                "core.hooksPath=/dev/null",
                "-c",
                "core.fsmonitor=false",
                "-c",
                "commit.gpgsign=false",
                "-c",
                "tag.gpgsign=false",
                "-c",
                "core.editor=true",
                "-c",
                "core.pager=cat",
                "-c",
                "protocol.ext.allow=never",
                "-c",
                "color.ui=false",
                "-c",
                "color.diff=false",
                "-c",
                "color.status=false",
                "-c",
                "color.branch=false",
                "-c",
                "log.showSignature=false",
                "-c",
                "diff.noprefix=false",
                "-c",
                "diff.mnemonicPrefix=false",
                "-c",
                "status.showUntrackedFiles=normal",
                "-c",
                "core.sshCommand=ssh",
                "-c",
                "credential.helper=",
                "-c",
                "core.askPass=",
                "status"
            ]
        );
    }

    #[test]
    fn a_pin_names_every_directory() {
        let opts = GitOptions {
            env: Some(BTreeMap::from([("GIT_COMMON_DIR".into(), "/evil".into())])),
            pin: Some(GitPin::At {
                git_dir: "/r/.git/worktrees/t".into(),
                work_tree: Some("/w/t".into()),
                common_dir: "/r/.git".into(),
            }),
            network: true,
            ..GitOptions::default()
        };
        let args = full_args(&["merge"], &opts);
        assert!(!args.iter().any(|a| a == "credential.helper="));
        assert_eq!(
            args.iter().rev().take(3).rev().collect::<Vec<_>>(),
            ["--git-dir=/r/.git/worktrees/t", "--work-tree=/w/t", "merge"]
        );
        assert_eq!(
            git_env(&opts).get("GIT_COMMON_DIR").map(String::as_str),
            Some("/r/.git")
        );
    }

    #[test]
    fn only_a_git_that_writes_gets_long() {
        let env = BTreeMap::new();
        let of = |args: &[&str], network| {
            let opts = GitOptions {
                network,
                ..GitOptions::default()
            };
            timeout_for(args, &opts, &env)
        };
        assert_eq!(of(&["status", "merge"], false), DEFAULT_TIMEOUT);
        assert_eq!(
            of(&["-c", "user.name=add", "merge", "x"], false),
            WRITE_TIMEOUT
        );
        assert_eq!(
            of(&["--literal-pathspecs", "add", "-u"], false),
            WRITE_TIMEOUT
        );
        assert_eq!(of(&["push", "origin", "x"], true), NETWORK_TIMEOUT);
        let env = BTreeMap::from([("CAPTAIN_GIT_WRITE_TIMEOUT_S".into(), "2".into())]);
        assert_eq!(
            timeout_for(&["worktree", "add"], &GitOptions::default(), &env),
            Duration::from_secs(2)
        );
    }

    #[tokio::test]
    async fn a_refused_pin_runs_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let opts = GitOptions {
            pin: Some(GitPin::Refused("no row".into())),
            ..GitOptions::default()
        };
        let out = git(dir.path(), &["init", "-q"], &opts).await;
        assert_eq!(out.code, REFUSED);
        assert!(!dir.path().join(".git").exists());
    }

    #[test]
    fn caller_git_vars_are_dropped() {
        let env = git_env(&GitOptions {
            env: Some(BTreeMap::from([
                ("GIT_DIR".into(), "/elsewhere".into()),
                ("HOME".into(), "/h".into()),
            ])),
            ..GitOptions::default()
        });
        assert!(!env.contains_key("GIT_DIR"));
        assert_eq!(env.get("HOME").map(String::as_str), Some("/h"));
        assert_eq!(
            env.get("GIT_TERMINAL_PROMPT").map(String::as_str),
            Some("0")
        );
    }

    #[tokio::test]
    async fn hooks_never_run() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path();
        let o = GitOptions::default();
        git_ok(p, &["init", "-q", "-b", "main"], &o).await.unwrap();
        let hooks = p.join(".git/hooks");
        std::fs::write(
            hooks.join("pre-commit"),
            format!("#!/bin/sh\ntouch {}/ran\n", p.display()),
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(
                hooks.join("pre-commit"),
                std::fs::Permissions::from_mode(0o755),
            )
            .unwrap();
        }
        git_ok(
            p,
            &[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "commit",
                "-q",
                "--allow-empty",
                "-m",
                "x",
            ],
            &o,
        )
        .await
        .unwrap();
        assert!(!p.join("ran").exists());
        let err = git_ok(p, &["rev-parse", "nope"], &o).await.unwrap_err();
        assert!(err.to_string().contains("git rev-parse nope failed"));
    }
}
