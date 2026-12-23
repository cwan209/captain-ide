//! `repo.create` (§15.1, Luke 12/20 "captain改成可以建repo"): a task whose work needs a repository
//! that does not exist yet gets one under the workspace, instead of only an existing one or
//! `--no-repo`. The local repository is reversible (a directory), so Captain makes it directly. A
//! GitHub copy is outward-facing: the person's own call makes it at once, an agent's goes through
//! a Needs-you ask (see [`remote`]).

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use captain_protocol::{CaptainError, ErrorCode, Role};
use serde::{Deserialize, Serialize};

use super::git::Worktrees;
use super::git::cmd::{GitOptions, git_ok};
use crate::bus::Subscription;
use crate::domain::{BoxFuture, Call, Domain, Registry};
use crate::events::Committed;
use crate::runtime::Runtime;
use crate::store::Store;

pub mod remote;
#[cfg(test)]
mod tests;

#[derive(Debug)]
pub struct NewRepos {
    rt: Arc<Runtime>,
    store: Arc<Store>,
    worktrees: Arc<Worktrees>,
    sub: Mutex<Option<Subscription>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateParams {
    pub name: String,
    pub description: Option<String>,
    pub github: Option<bool>,
    pub public: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum RemoteState {
    None,
    Created,
    Asked,
    Failed,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Remote {
    pub state: RemoteState,
    pub url: Option<String>,
    pub ask_id: Option<String>,
    pub error: Option<String>,
}

impl Remote {
    const NONE: Self = Self {
        state: RemoteState::None,
        url: None,
        ask_id: None,
        error: None,
    };
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Created {
    pub repo: String,
    pub path: String,
    pub remote: Remote,
}

fn validation(msg: impl Into<String>) -> CaptainError {
    CaptainError::new(ErrorCode::Validation, msg)
}

/// The snapshot checks the characters; these names are still not a directory of their own.
fn check_name(name: &str) -> Result<(), CaptainError> {
    if name == "." || name == ".." || name.starts_with('.') || name.contains('/') {
        return Err(validation(format!("{name} is not a repository name")));
    }
    Ok(())
}

/// The first README: the name as its heading and the person's line under it.
fn readme(name: &str, description: Option<&str>) -> String {
    match description.map(str::trim).filter(|d| !d.is_empty()) {
        Some(d) => format!("# {name}\n\n{d}\n"),
        None => format!("# {name}\n"),
    }
}

impl NewRepos {
    #[must_use]
    pub fn new(rt: Arc<Runtime>, store: Arc<Store>, worktrees: Arc<Worktrees>) -> Arc<Self> {
        Arc::new(Self {
            rt,
            store,
            worktrees,
            sub: Mutex::new(None),
        })
    }

    /// No pin: the directory is new and empty, so there is no `.git` an agent could have written;
    /// and a pin to the workspace's own repository would point `git init` at that one.
    fn git_opts(&self) -> GitOptions {
        GitOptions {
            env: self.worktrees.git_options(self.worktrees.workspace()).env,
            ..GitOptions::default()
        }
    }

    pub async fn create(&self, p: CreateParams, call: &Call) -> Result<Created, CaptainError> {
        check_name(&p.name)?;
        // task.create refuses a repo in Captain's home, as when the workspace is set inside it:
        // the new repository does not exist yet, so check where it would go.
        self.worktrees
            .refuse_home(&self.worktrees.workspace().to_string_lossy())?;
        let path = self.worktrees.workspace().join(&p.name);
        let github = p.github.unwrap_or(false);
        let exists = path.symlink_metadata().is_ok();
        if exists {
            self.existing(&path, &p.name, github).await?;
        } else {
            self.init(&path, &p.name, p.description.as_deref()).await?;
        }
        let remote = if github {
            let public = p.public.unwrap_or(false);
            if call.caller.kind == Role::User {
                self.make_remote(&path, &p.name, public).await
            } else {
                self.ask_remote(&call.caller, &p.name, public)?
            }
        } else {
            Remote::NONE
        };
        tracing::info!(
            repo = p.name,
            actor = call.caller.actor,
            exists,
            "repo.create"
        );
        Ok(Created {
            repo: p.name,
            path: path.to_string_lossy().into_owned(),
            remote,
        })
    }

    /// An existing directory is refused, except a repository of the workspace that has no
    /// `origin` yet when a GitHub copy is asked for (#416: made locally first, "put it on GitHub"
    /// later).
    async fn existing(&self, path: &Path, name: &str, github: bool) -> Result<(), CaptainError> {
        let is_repo = !path.is_symlink() && self.worktrees.is_repo(path).await;
        let has_origin = is_repo
            && git_ok(path, &["remote"], &self.worktrees.git_options(path))
                .await
                .is_ok_and(|out| out.lines().any(|l| l.trim() == "origin"));
        if github && is_repo && !has_origin {
            return Ok(());
        }
        let hint = match (is_repo, has_origin) {
            (true, true) => {
                format!("it is already a repository with an origin: give the task --repo {name}")
            }
            (true, false) => format!(
                "it is already a repository: give the task --repo {name}; add --github to put it on GitHub"
            ),
            _ => "pick another name, or move that directory away first".to_owned(),
        };
        Err(CaptainError::new(
            ErrorCode::Conflict,
            format!("{} already exists", path.display()),
        )
        .with_hint(hint))
    }

    /// `main` with one commit, so a tree can branch from it at once. A half-made directory is
    /// removed again: a retry with the same name must not hit "already exists".
    async fn init(
        &self,
        path: &Path,
        name: &str,
        description: Option<&str>,
    ) -> Result<(), CaptainError> {
        let failed = |e: std::io::Error| {
            CaptainError::new(
                ErrorCode::Internal,
                format!("cannot make {}: {e}", path.display()),
            )
        };
        if let Some(workspace) = path.parent() {
            std::fs::create_dir_all(workspace).map_err(failed)?;
        }
        // Fails when it is there: made by a second call at the same moment, it would be shared,
        // and the call that failed would remove what the other had just reported as made.
        match std::fs::create_dir(path) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                return self.existing(path, name, false).await;
            }
            Err(e) => return Err(failed(e)),
        }
        let r = self.init_in(path, name, description).await;
        if r.is_err() {
            let _ = std::fs::remove_dir_all(path);
        }
        r
    }

    async fn init_in(
        &self,
        path: &Path,
        name: &str,
        description: Option<&str>,
    ) -> Result<(), CaptainError> {
        let o = self.git_opts();
        git_ok(path, &["init", "--quiet", "--initial-branch=main"], &o).await?;
        std::fs::write(path.join("README.md"), readme(name, description)).map_err(|e| {
            CaptainError::new(ErrorCode::Internal, format!("cannot write README.md: {e}"))
        })?;
        git_ok(path, &["add", "README.md"], &o).await?;
        // The person's own identity when git has one; else the commit would fail outright.
        let named = git_ok(path, &["config", "user.email"], &o)
            .await
            .is_ok_and(|s| !s.is_empty());
        let mut args = Vec::new();
        if !named {
            args.extend([
                "-c",
                "user.name=Captain",
                "-c",
                "user.email=captain@localhost",
            ]);
        }
        args.extend(["commit", "--quiet", "-m", "Initial commit"]);
        git_ok(path, &args, &o).await?;
        Ok(())
    }

    fn on_committed(self: &Arc<Self>, batch: &Committed) {
        let ids = remote::answered(batch);
        if ids.is_empty() {
            return;
        }
        let me = Arc::clone(self);
        tokio::spawn(async move {
            for id in ids {
                if let Err(e) = me.on_answer(&id).await {
                    tracing::warn!(ask = id, error = %e, "could not handle a GitHub repo ask");
                }
            }
        });
    }

    fn path_of(&self, name: &str) -> PathBuf {
        self.worktrees.workspace().join(name)
    }
}

impl Domain for NewRepos {
    fn name(&self) -> &'static str {
        "repos"
    }

    /// The person's answer to a GitHub ask is applied however it was given (UI, TUI, CLI).
    fn start(self: Arc<Self>) -> BoxFuture<'static, Result<(), CaptainError>> {
        let me = Arc::clone(&self);
        let sub = self.rt.bus.on(move |b: &Committed| me.on_committed(b));
        *self.sub.lock().unwrap_or_else(PoisonError::into_inner) = Some(sub);
        Box::pin(async { Ok(()) })
    }

    fn stop(self: Arc<Self>) -> BoxFuture<'static, ()> {
        self.sub
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        Box::pin(async {})
    }

    fn register(self: Arc<Self>, reg: &mut Registry) -> Result<(), CaptainError> {
        let me = Arc::clone(&self);
        reg.method("repo.create", move |p: CreateParams, call: Call| {
            let me = Arc::clone(&me);
            async move { me.create(p, &call).await }
        })?;
        Ok(())
    }
}
