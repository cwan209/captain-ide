//! What a Codex run may touch, as a permission profile of its own. Codex's automatic review looks
//! only at steps that leave its sandbox, so a run without one would be checked by nobody: the
//! sandbox stays on, also for a worker that Claude's auto mode would judge.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use super::toml::{string, table};
use crate::claude_code::sandbox::fs_rules;
use crate::types::{SandboxSpec, SpawnSpec};

/// The profile's name, in Codex's `/permissions` too.
const PROFILE: &str = "quoll";

/// Caches that builds and tests fill, below the person's home. Without them the first
/// `cargo build` or `npm install` of every task would be a step for the review.
pub(crate) const CACHES: [&str; 8] = [
    ".cache",
    ".cargo/git",
    ".cargo/registry",
    ".gradle",
    ".m2/repository",
    ".npm",
    "Library/Caches",
    "go/pkg",
];

/// Codex's sign-in, which no command needs.
const SIGN_IN: &str = "auth.json";

/// Where Codex keeps its settings, sign-in and sessions.
#[must_use]
pub fn codex_home(env: &BTreeMap<String, String>) -> Option<PathBuf> {
    env.get("CODEX_HOME")
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
        .or_else(|| env.get("HOME").map(|h| Path::new(h).join(".codex")))
}

/// The git directory of the worktree at `cwd`, which its `.git` file names. Codex keeps that one
/// closed even inside a writable repository, until it is named itself: `git commit` failed.
fn worktree_git_dir(cwd: &str) -> Option<String> {
    let text = std::fs::read_to_string(Path::new(cwd).join(".git")).ok()?;
    let dir = Path::new(text.trim().strip_prefix("gitdir:")?.trim());
    dir.is_absolute().then(|| dir.display().to_string())
}

/// The person's own temporary directory on macOS, for a daemon whose is `tmp`. `mktemp` goes there
/// whatever `$TMPDIR` says, and a run's `$TMPDIR` is a directory of its own.
pub(crate) fn users_tmp(tmp: &Path) -> Option<String> {
    let dir = tmp.canonicalize().ok()?;
    dir.starts_with("/private/var/folders")
        .then(|| dir.display().to_string())
}

/// Each path once: what is closed wins over what is open.
fn filesystem(spec: &SpawnSpec, s: &SandboxSpec) -> BTreeMap<String, &'static str> {
    let rules = fs_rules(s);
    let mut out = BTreeMap::from([(":root".to_owned(), "read")]);
    let mut set = |path: String, access| {
        let path = match path.trim_end_matches('/') {
            "" => return,
            p => p.to_owned(),
        };
        out.insert(path, access);
    };
    for t in [":tmpdir", ":slash_tmp"] {
        set(t.to_owned(), "write");
    }
    for c in CACHES {
        set(
            format!("{}/{c}", s.user_home.trim_end_matches('/')),
            "write",
        );
    }
    for dir in [&spec.tmp_dir, &s.tmp_dir].into_iter().flatten() {
        set(dir.clone(), "write");
    }
    if let Some(dir) = users_tmp(&std::env::temp_dir()) {
        set(dir, "write");
    }
    let read_only = spec.policy.read_only_cwd == Some(true) || !rules.read_only.is_empty();
    if read_only {
        set(spec.cwd.clone(), "read");
    } else {
        set(spec.cwd.clone(), "write");
        for dir in rules.allow_write {
            set(dir, "write");
        }
        if let Some(dir) = worktree_git_dir(&spec.cwd) {
            set(dir, "write");
        }
    }
    for p in rules.deny_write {
        set(p, "read");
    }
    for p in rules.secrets.into_iter().chain(rules.secret_dirs) {
        set(p, "deny");
    }
    if let Some(home) = codex_home(&spec.host_env) {
        set(home.join(SIGN_IN).display().to_string(), "deny");
    }
    out
}

/// The `-c` values for what the run may touch.
#[must_use]
pub fn config(spec: &SpawnSpec) -> Vec<String> {
    let Some(s) = &spec.sandbox else {
        // `CAPTAIN_SANDBOX=0`.
        return vec![format!("sandbox_mode={}", string("danger-full-access"))];
    };
    let files = filesystem(spec, s);
    let files = table(files.iter().map(|(p, a)| (p, string(a))));
    // `capi` talks to the daemon's socket, which Codex opens only together with the network.
    let network = table([("enabled", "true".to_owned())]);
    let profile = table([("filesystem", files), ("network", network)]);
    vec![
        format!("default_permissions={}", string(PROFILE)),
        format!("permissions={}", table([(PROFILE, profile)])),
    ]
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use serde_json::{Value, json};

    fn worker() -> SpawnSpec {
        let golden = include_str!("../../tests/golden/claude-code.json");
        let g: Value = serde_json::from_str(golden).unwrap();
        let specs = g["specs"].as_object().unwrap();
        let of = specs
            .values()
            .find(|s| s["role"] == json!("worker") && s["sandbox"].is_object());
        serde_json::from_value(of.unwrap().clone()).unwrap()
    }

    #[test]
    fn a_worker_writes_its_worktree_and_its_git_data_and_reads_no_secret() {
        let dir = std::env::temp_dir().join(format!("codex-permissions-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let git = "/Users/l/repo/.git/worktrees/t_1";
        std::fs::write(dir.join(".git"), format!("gitdir: {git}\n")).unwrap();
        let mut spec = worker();
        spec.cwd = dir.display().to_string();
        let files = filesystem(&spec, spec.sandbox.as_ref().unwrap());
        std::fs::remove_dir_all(&dir).unwrap();

        for (path, access) in [
            (":root", "read"),
            (spec.cwd.as_str(), "write"),
            ("/Users/l/repo/.git", "write"),
            (git, "write"),
            ("/Users/l/repo/.git/hooks", "read"),
            ("/Users/l/.ssh", "read"),
            ("/Users/l/.captain/user.key", "deny"),
            ("/Users/l/.captain/runs", "deny"),
            ("/Users/l/.codex/auth.json", "deny"),
        ] {
            assert_eq!(files.get(path), Some(&access), "{path}");
        }
    }

    #[test]
    fn a_role_that_only_reads_writes_neither_the_directory_nor_the_repository() {
        let mut spec = worker();
        spec.policy.read_only_cwd = Some(true);
        let files = filesystem(&spec, spec.sandbox.as_ref().unwrap());
        assert_eq!(files.get(&spec.cwd), Some(&"read"));
        assert_ne!(files.get("/Users/l/repo/.git"), Some(&"write"));
    }

    #[test]
    fn without_quolls_sandbox_there_is_none() {
        let mut spec = worker();
        spec.sandbox = None;
        assert_eq!(config(&spec), ["sandbox_mode=\"danger-full-access\""]);
    }
}
