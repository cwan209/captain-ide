//! Making a new worktree usable for the repository's own checks (dogfood #346): a JavaScript
//! worktree had no `node_modules` and no husky hooks, so the worker ran `pnpm install` outside its
//! sandbox (a card for the person each time) and commits skipped pre-commit.
//!
//! The daemon runs outside the sandbox and agents can write every worktree, so what it runs here
//! must not execute anything an agent wrote (§22.5):
//! - commands the person put in config.json (`setup.repos`) run as written, like verify.commands;
//! - otherwise, only when the files that steer an install are the same as on the default branch
//!   (so they are the person's), the lockfile's package manager installs with lifecycle scripts
//!   off. Any change there and the worker installs inside its sandbox instead;
//! - a gitignored hooks directory (husky's `.husky/_`, made by an install script) is copied from
//!   the person's own checkout, which runs nothing.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use captain_core::domains::tasks::LogParams;
use captain_protocol::CaptainError;

use super::Worktrees;
use crate::domains::proc::{self, Spec};

/// What config.json says about preparing worktrees, read at each new worktree.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SetupPlan {
    /// The person's own commands for this repository: they replace the automatic install.
    pub commands: Option<Vec<String>>,
    /// `setup.auto: false` turns the automatic install off.
    pub auto: bool,
}

pub type SetupOf = Arc<dyn Fn(&Path) -> SetupPlan + Send + Sync>;

const TIMEOUT: Duration = Duration::from_secs(600);
const TAIL: usize = 1500;

/// Files and directories whose content decides what an install runs or fetches.
const STEERING: [&str; 14] = [
    "package.json",
    "pnpm-lock.yaml",
    "pnpm-workspace.yaml",
    "package-lock.json",
    "npm-shrinkwrap.json",
    "yarn.lock",
    "bun.lock",
    "bun.lockb",
    "bunfig.toml",
    ".npmrc",
    ".pnpmfile.cjs",
    ".yarnrc",
    ".yarnrc.yml",
    ".yarn",
];

/// The install for the lockfile at the worktree's top, scripts off; `None` for no JS project.
#[must_use]
pub fn auto_install(dir: &Path) -> Option<Vec<&'static str>> {
    let has = |f: &str| dir.join(f).exists();
    if !has("package.json") {
        return None;
    }
    let cmd: &[&str] = if has("pnpm-lock.yaml") {
        &[
            "pnpm",
            "install",
            "--frozen-lockfile",
            "--prefer-offline",
            "--ignore-scripts",
        ]
    } else if has("package-lock.json") || has("npm-shrinkwrap.json") {
        &[
            "npm",
            "ci",
            "--ignore-scripts",
            "--prefer-offline",
            "--no-audit",
            "--no-fund",
        ]
    } else if has("yarn.lock") && has(".yarnrc.yml") {
        &["yarn", "install", "--immutable", "--mode=skip-build"]
    } else if has("yarn.lock") {
        &[
            "yarn",
            "install",
            "--frozen-lockfile",
            "--ignore-scripts",
            "--prefer-offline",
        ]
    } else if has("bun.lock") || has("bun.lockb") {
        &["bun", "install", "--frozen-lockfile", "--ignore-scripts"]
    } else {
        return None;
    };
    Some(cmd.to_vec())
}

/// A changed path that steers an install, at any depth (workspaces have their own package.json).
#[must_use]
pub fn steers_install(path: &str) -> bool {
    path.split('/').any(|part| STEERING.contains(&part))
}

fn env() -> BTreeMap<String, String> {
    let mut env: BTreeMap<String, String> = proc::host_env()
        .into_iter()
        .filter(|(k, _)| !k.starts_with("GIT_"))
        .collect();
    // No prompt can be answered here: corepack's download question, pnpm's TTY checks.
    env.insert("CI".into(), "1".into());
    env.insert("COREPACK_ENABLE_DOWNLOAD_PROMPT".into(), "0".into());
    env
}

impl Worktrees {
    /// Called once for each worktree the daemon creates; never fails the worktree, it reports.
    pub(super) async fn prepare(&self, task_id: &str, path: &Path, repo: &Path, base_sha: &str) {
        let mut notes = Vec::new();
        if let Some(common) = self.common_dir(repo).await {
            match super::exclude::add_cache_excludes(Path::new(&common)) {
                Ok(true) => tracing::info!(task_id, common, "cache excludes written"),
                Ok(false) => {}
                Err(e) => tracing::warn!(task_id, common, error = %e, "cache excludes not written"),
            }
        }
        if let Some(n) = self.copy_hooks(path, repo).await {
            notes.push(n);
        }
        let plan = self.setup.get().map_or(
            SetupPlan {
                commands: None,
                auto: true,
            },
            |f| f(repo),
        );
        if let Some(n) = self.install(path, repo, base_sha, &plan).await {
            notes.push(n);
        }
        if notes.is_empty() {
            return;
        }
        let p = LogParams {
            id: task_id.to_owned(),
            kind: "note".into(),
            text: format!("Worktree setup: {}", notes.join(" ")),
        };
        if let Err(e) = self
            .store()
            .command_as("system", |c, ctx| c.task_log(ctx, &p))
        {
            tracing::warn!(task_id, error = %e, "worktree setup note not logged");
        }
    }

    /// A file that steers an install and that this task tree changed. Counted from where `base` left
    /// the default branch, the person's or origin's: compared with that branch as it is now, a
    /// `package.json` that others merged since was called the tree's, and nothing was installed
    /// (exploratory HS158, 12/24).
    pub(super) async fn steered_by_tree(
        &self,
        repo: &Path,
        base: &str,
    ) -> Result<Option<String>, CaptainError> {
        let name = self.default_branch(repo).await;
        let mut from = vec![self.default_ref(repo).await];
        if self.on_origin(repo, &name).await {
            from.push(self.remote_ref(repo, &name).await);
        }
        let mut out = Ok(None);
        for default in from {
            let range = format!("{default}...{base}");
            out = self
                .g(repo, &["diff", "--name-only", &range, "--"])
                .await
                .map(|d| d.lines().find(|l| steers_install(l)).map(str::to_owned));
            if matches!(out, Ok(None)) {
                break;
            }
        }
        out
    }

    async fn install(
        &self,
        path: &Path,
        repo: &Path,
        base: &str,
        plan: &SetupPlan,
    ) -> Option<String> {
        let commands: Vec<String> = if let Some(cmds) = &plan.commands {
            cmds.clone()
        } else {
            if !plan.auto {
                return None;
            }
            let cmd = auto_install(path)?;
            if let Some(f) = self.steered_by_tree(repo, base).await.ok()? {
                return Some(format!(
                    "dependencies not installed: {f} differs from the default branch (this task tree changed it), and Quoll installs only what the person's own branch sets up; the worker installs them itself (`{}`).",
                    cmd.join(" ")
                ));
            }
            vec![cmd.join(" ")]
        };
        let mut done = Vec::new();
        for c in commands {
            let started = Instant::now();
            let out = proc::run(Spec {
                program: "sh",
                args: vec!["-c".into(), format!("exec 2>&1; {c}")],
                cwd: Some(path),
                env: env(),
                stdin: None,
                timeout: TIMEOUT,
                tail: TAIL,
                ..Spec::default()
            })
            .await;
            if out.code != 0 || out.timed_out {
                let why = if out.timed_out {
                    "timed out".to_owned()
                } else {
                    format!("exit {}", out.code)
                };
                return Some(format!(
                    "`{c}` failed ({why}):\n{}\n{}",
                    out.stdout.trim(),
                    out.stderr.trim()
                ));
            }
            done.push(format!("`{c}` ({} s)", started.elapsed().as_secs()));
        }
        Some(format!("ran {}.", done.join(", ")))
    }

    /// husky points `core.hooksPath` at `.husky/_`, which its install script makes and git
    /// ignores: a new worktree has the setting but not the directory, so no hook ever ran.
    async fn copy_hooks(&self, path: &Path, repo: &Path) -> Option<String> {
        // --local: the daemon's own `-c core.hooksPath=/dev/null` would answer otherwise.
        let out = self
            .raw(repo, &["config", "--local", "--get", "core.hooksPath"])
            .await;
        let rel = out.stdout.trim();
        if out.code != 0 || rel.is_empty() || rel.starts_with('/') || rel.contains("..") {
            return None;
        }
        let from = repo.join(rel);
        let to = path.join(rel);
        if !from.is_dir() || to.exists() {
            return None;
        }
        let n = match copy_dir(&from, &to) {
            Ok(n) => n,
            Err(e) => return Some(format!("could not copy the hooks in `{rel}`: {e}.")),
        };
        // Copied files must never end up in a commit: husky's own `_/.gitignore` (`*`) keeps them
        // out; a hooks directory that would show up in git status is taken away again.
        let status = self
            .raw(
                path,
                &["status", "--porcelain", "--untracked-files=all", "--", rel],
            )
            .await;
        if status.code != 0 || !status.stdout.trim().is_empty() {
            let _ = std::fs::remove_dir_all(&to);
            return None;
        }
        Some(format!(
            "copied {n} hook files of `{rel}` from {}.",
            repo.display()
        ))
    }
}

/// Regular files only, modes kept; links are skipped, so nothing points out of the worktree.
fn copy_dir(from: &Path, to: &Path) -> std::io::Result<usize> {
    std::fs::create_dir_all(to)?;
    let mut n = 0;
    for e in std::fs::read_dir(from)? {
        let e = e?;
        let ty = e.file_type()?;
        let dst = to.join(e.file_name());
        if ty.is_dir() {
            n += copy_dir(&e.path(), &dst)?;
        } else if ty.is_file() {
            std::fs::copy(e.path(), &dst)?;
            n += 1;
        }
    }
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_lockfile_picks_the_installer() {
        let d = tempfile::tempdir().unwrap();
        assert_eq!(auto_install(d.path()), None);
        std::fs::write(d.path().join("package.json"), "{}").unwrap();
        assert_eq!(
            auto_install(d.path()),
            None,
            "no lockfile, nothing frozen to install"
        );
        std::fs::write(d.path().join("pnpm-lock.yaml"), "").unwrap();
        let pnpm = auto_install(d.path()).unwrap();
        assert_eq!(pnpm[0], "pnpm");
        assert!(pnpm.contains(&"--ignore-scripts"));
    }

    #[test]
    fn steering_files_at_any_depth() {
        for p in [
            "package.json",
            "packages/a/package.json",
            ".npmrc",
            ".yarn/plugins/x.cjs",
        ] {
            assert!(steers_install(p), "{p}");
        }
        for p in ["src/index.ts", "README.md", "docs/package.json.md"] {
            assert!(!steers_install(p), "{p}");
        }
    }
}
