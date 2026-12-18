//! Running git and gh. Agents can write to every worktree, so nothing in a repository may make git
//! execute code for the daemon: hooks and fsmonitor are off, the system config is not read, and
//! neither tool ever prompts (§22.5). `gh` uses the person's own login (§14.2), never a token
//! Captain stores.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

use captain_protocol::{CaptainError, ErrorCode};

use crate::domains::proc::{self, Output, Spec};

const SAFE: [&str; 4] = [
    "-c",
    "core.hooksPath=/dev/null",
    "-c",
    "core.fsmonitor=false",
];
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Default)]
pub struct GitOptions {
    /// Environment of the daemon's host (`None`: the daemon's own); HOME is needed for the
    /// person's global identity.
    pub env: Option<BTreeMap<String, String>>,
    pub timeout: Option<Duration>,
}

/// Arguments every daemon git call starts with; public for the test that pins them.
#[must_use]
pub fn safe_args(args: &[&str]) -> Vec<String> {
    SAFE.iter().chain(args).map(|s| (*s).to_owned()).collect()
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
    env
}

pub async fn git(cwd: &Path, args: &[&str], opts: &GitOptions) -> Output {
    proc::run(Spec {
        program: "git",
        args: safe_args(args),
        cwd: Some(cwd),
        env: git_env(opts),
        stdin: None,
        timeout: opts.timeout.unwrap_or(DEFAULT_TIMEOUT),
        tail: 0,
    })
    .await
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
    let out = git(cwd, args, opts).await;
    if out.code != 0 {
        return Err(GitError {
            args: args.iter().map(|s| (*s).to_owned()).collect(),
            output: out,
        });
    }
    Ok(out.stdout.trim().to_owned())
}

#[derive(Debug, Clone, Default)]
pub struct GhOptions<'a> {
    /// Request body on stdin (`gh api graphql --input -`).
    pub input: Option<&'a str>,
    pub env: Option<BTreeMap<String, String>>,
    pub timeout: Option<Duration>,
    /// `gh pr` commands act on the repository this directory is in.
    pub cwd: Option<&'a Path>,
}

pub async fn run_gh(args: &[&str], opts: &GhOptions<'_>) -> Output {
    let mut env = opts.env.clone().unwrap_or_else(proc::host_env);
    // Never prompt, never page, never open a browser from a background daemon.
    env.insert("GH_PROMPT_DISABLED".into(), "1".into());
    env.insert("GH_NO_UPDATE_NOTIFIER".into(), "1".into());
    env.insert("GH_PAGER".into(), "cat".into());
    proc::run(Spec {
        program: "gh",
        args: args.iter().map(|s| (*s).to_owned()).collect(),
        cwd: opts.cwd,
        env,
        stdin: Some(opts.input.unwrap_or("")),
        timeout: opts.timeout.unwrap_or(DEFAULT_TIMEOUT),
        tail: 0,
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
                "status"
            ]
        );
    }

    #[test]
    fn caller_git_vars_are_dropped() {
        let env = git_env(&GitOptions {
            env: Some(BTreeMap::from([
                ("GIT_DIR".into(), "/elsewhere".into()),
                ("HOME".into(), "/h".into()),
            ])),
            timeout: None,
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
