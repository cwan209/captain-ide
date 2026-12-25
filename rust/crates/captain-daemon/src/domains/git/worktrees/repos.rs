//! Which repository a tree works in, and git queries about repositories and branches.

use std::path::{Path, PathBuf};
use std::time::Duration;

use captain_core::Task;
use captain_protocol::{CaptainError, ErrorCode};
use futures_util::StreamExt as _;

use super::super::cmd::link_back;
use super::super::hiccup;
use super::super::land::has_no_origin;
use super::super::repo_guard;
use super::closed::check_open;

const REFUSED: &str = "git refuses the repository";
use super::pin::{check_registered, pin_repo};
use super::scan::Scan;
use super::{Repos, Worktrees, after_prefix, exists, same_path, validation};
use crate::domains::proc;

/// `git` runs at once while listing: a workspace can hold hundreds of repositories.
const GIT_CHECKS: usize = 8;

/// A new task waits this long for origin at most, then starts from what is here.
const FETCH_TIMEOUT: Duration = Duration::from_secs(20);

/// What [`Worktrees::default_ref`] says when nothing tells which branch is the default.
pub const NO_DEFAULT: &str = "HEAD";

impl Worktrees {
    /// Captain's home (`worktrees_dir` is always `<home>/worktrees`).
    fn captain_home(&self) -> &Path {
        self.d
            .worktrees_dir
            .parent()
            .unwrap_or(&self.d.worktrees_dir)
    }

    /// Where a `repo` value points when it is not one an agent may set on its own (§15.1, Luke
    /// 12/19): a directory outside the workspace once symlinks are resolved, or a repository the
    /// workspace merely sits in. No git runs in a directory outside the workspace.
    pub async fn outside_for_agent(&self, repo: &str) -> Result<Option<PathBuf>, CaptainError> {
        let dir = repo_guard::repo_dir(&self.d.workspace, repo);
        if let Some(real) =
            repo_guard::outside_workspace(&self.d.workspace, self.captain_home(), &dir)
        {
            return Ok(Some(real));
        }
        let top = self.resolve_repo(Some(repo)).await?;
        Ok(
            repo_guard::outside_workspace(&self.d.workspace, self.captain_home(), Path::new(&top))
                .map(|_| std::fs::canonicalize(&dir).unwrap_or(dir)),
        )
    }

    /// A `repo` in Captain's own home (worktrees, run directories) is never one to work in.
    pub fn refuse_home(&self, repo: &str) -> Result<(), CaptainError> {
        let dir = repo_guard::repo_dir(&self.d.workspace, repo);
        match std::fs::canonicalize(&dir) {
            Ok(real) if repo_guard::in_home(self.captain_home(), &real) => {
                Err(validation(format!(
                    "{} is in Quoll's home, not a repository to work in",
                    real.display()
                ))
                .with_hint("repo is a directory under the workspace, or a repository of your own"))
            }
            _ => Ok(()),
        }
    }

    /// Checked again before git runs in a tree's repository: one outside the workspace must be the
    /// person's pick (an agent's goes through Needs you), and never Captain's home. A database
    /// that does not say who set it leaves the path checks alone.
    fn check_tree_repo(&self, root: &Task) -> Result<(), CaptainError> {
        let Some(repo) = root.repo.as_deref().filter(|_| !root.no_repo) else {
            return Ok(());
        };
        self.refuse_home(repo)?;
        let dir = repo_guard::repo_dir(&self.d.workspace, repo);
        let Some(real) =
            repo_guard::outside_workspace(&self.d.workspace, self.captain_home(), &dir)
        else {
            return Ok(());
        };
        match repo_guard::repo_set_by(self.store(), &root.id)? {
            Some((actor, kind)) if actor != "user" && kind != "task.moved" => Err(CaptainError::new(
                ErrorCode::Forbidden,
                format!(
                    "task {}'s repository {} is outside the workspace and was set by {actor}, not the user",
                    root.id,
                    real.display()
                ),
            )
            .with_hint(format!(
                "only the user points a tree outside the workspace: capi task set {} --no-repo, then --repo {} (each with --expect-version <v>)",
                root.id,
                real.display()
            ))),
            _ => Ok(()),
        }
    }

    /// The repository a task's tree works in (§15.1): where its worktree was made, or its tree's
    /// first one, else its top-level task's `repo` resolved against the workspace. `None`: the
    /// workspace itself.
    pub async fn repo_for(&self, task_id: Option<&str>) -> Result<String, CaptainError> {
        let Some(task_id) = task_id else {
            return self.resolve_repo(None).await;
        };
        if let Some(rec) = self.record_of(task_id)? {
            return Ok(rec.repo);
        }
        let root = self.root_of(task_id)?;
        if root.no_repo {
            return Err(
                validation(format!("task {task_id}'s tree works in no repository")).with_hint(
                    "it has no branch, diff or commits; its files are in its plain directory",
                ),
            );
        }
        if let Some(repo) = self.tree_repo(&root)? {
            return Ok(repo);
        }
        self.check_tree_repo(&root)?;
        // The person reads this error in a stuck ask: it names the command that fixes it.
        self.require_repo(RepoOf::Task(task_id)).await?;
        self.resolve_repo(root.repo.as_deref()).await
    }

    /// A tree's repository must be settled before its work can run (§15.2; Luke 12/17: a tree
    /// approved in a workspace of repositories failed only when its first subtask started).
    pub async fn require_repo(&self, of: RepoOf<'_>) -> Result<(), CaptainError> {
        let (root, title, repo, no_repo) = match of {
            RepoOf::Task(id) => {
                let r = self.root_of(id)?;
                if !r.no_repo && self.tree_repo(&r)?.is_some() {
                    return Ok(());
                }
                self.check_tree_repo(&r)?;
                let (t, repo, nr) = (r.title.clone(), r.repo.clone(), r.no_repo);
                (Some(r), t, repo, nr)
            }
            RepoOf::New {
                title,
                repo,
                no_repo,
            } => (None, title.to_owned(), repo.map(str::to_owned), no_repo),
        };
        if no_repo {
            return Ok(());
        }
        match self.resolve_repo(repo.as_deref()).await {
            Ok(_) => Ok(()),
            // Another repository is no way out when git itself fails.
            Err(e) if e.body.message.starts_with(REFUSED) => Err(e),
            Err(e) if e.code() == ErrorCode::Validation => {
                let name = root.as_ref().map_or_else(
                    || format!("\"{title}\""),
                    |r| format!("\"{}\" ({})", r.title, r.id),
                );
                let hint = root.as_ref().map_or_else(
                    || "give it --repo <directory under the workspace>, or --no-repo when the work is not code in a repository (`capi repos` lists them)".to_owned(),
                    |r| format!("capi task set {} --repo <directory under the workspace> --expect-version {}, or --no-repo when the work is not code in a repository (`capi repos` lists them)", r.id, r.version),
                );
                Err(validation(format!(
                    "{name} has no repository to run in: {}",
                    e.body.message
                ))
                .with_hint(hint))
            }
            Err(e) => Err(e),
        }
    }

    /// The repository the tree already has work in, whatever its `repo` names by now: after a
    /// change of workspace that can be another one of the same name, without the tree's branches.
    /// Not at its place is an error: another `--repo` is refused then, so that is no advice.
    pub(super) fn tree_repo(&self, root: &Task) -> Result<Option<String>, CaptainError> {
        let all = self.store().query(|c| c.worktrees_in_subtree(&root.id))?;
        let own = all.iter().find(|w| w.task_id == root.id);
        let Some(w) = own.or_else(|| all.first()) else {
            return Ok(None);
        };
        if Path::new(&w.repo).exists() {
            return Ok(Some(w.repo.clone()));
        }
        let said = format!(
            "\"{}\" has work in the repository {}, which is not there",
            root.title, w.repo
        );
        Err(
            CaptainError::new(ErrorCode::NotFound, said).with_hint(format!(
                "if you moved it, a link at the old place is enough: {}",
                link_back("<where it is now>", Path::new(&w.repo))
            )),
        )
    }

    /// The workspace and the repositories in it, also in folders (system.repos).
    pub async fn repos(&self) -> Result<Repos, CaptainError> {
        let ws = &self.d.workspace;
        check_open(ws).await?;
        let (root, home) = (ws.clone(), self.captain_home().to_path_buf());
        let names = tokio::task::spawn_blocking(move || {
            let user_home = std::env::var_os("HOME").map(PathBuf::from);
            Scan {
                workspace: &root,
                captain_home: &home,
                user_home: user_home.as_deref(),
            }
            .candidates()
        })
        .await
        .unwrap_or_default();
        let repos = futures_util::stream::iter(names)
            .map(|name| async move { self.is_repo(&ws.join(&name)).await.then_some(name) })
            .buffered(GIT_CHECKS)
            .filter_map(std::future::ready)
            .collect()
            .await;
        Ok(Repos {
            workspace: ws.to_string_lossy().into_owned(),
            workspace_is_repo: self.is_repo(ws).await,
            repos,
        })
    }

    /// The directory is a repository of its own, not one inside another's.
    pub async fn is_repo(&self, dir: &Path) -> bool {
        if self.raw(dir, &["rev-parse", "--git-dir"]).await.code != 0 {
            return false;
        }
        // A directory inside the workspace's own repository is not a repository of its own.
        let top = self.raw(dir, &["rev-parse", "--show-toplevel"]).await;
        if top.code == 0 && !top.stdout.trim().is_empty() {
            return same_path(Path::new(top.stdout.trim()), dir);
        }
        let bare = self.raw(dir, &["rev-parse", "--is-bare-repository"]).await;
        bare.code == 0 && bare.stdout.trim() == "true"
    }

    /// A repository's top level, or its git directory when it is bare. A name is a directory under
    /// the workspace.
    pub async fn resolve_repo(&self, repo: Option<&str>) -> Result<String, CaptainError> {
        let dir = match repo {
            None => self.d.workspace.clone(),
            Some(r) if r.starts_with('/') => PathBuf::from(r),
            Some(r) => self.d.workspace.join(r),
        };
        let top = self.raw(&dir, &["rev-parse", "--show-toplevel"]).await;
        if top.code == 0 && !top.stdout.trim().is_empty() {
            return Ok(top.stdout.trim().to_owned());
        }
        let bare = self.raw(&dir, &["rev-parse", "--is-bare-repository"]).await;
        if bare.code == 0 && bare.stdout.trim() == "true" {
            return self.g(&dir, &["rev-parse", "--absolute-git-dir"]).await;
        }
        check_open(&dir).await?;
        // Both look like "not a git repository" to the person, who then looks at the wrong thing.
        // Not `validation`: another --repo would not help, so the caller keeps these hints.
        if top.code == proc::NOT_STARTED && dir.is_dir() {
            return Err(CaptainError::new(ErrorCode::Internal, top.stderr)
                .with_hint("install git, then restart the daemon"));
        }
        if repo.is_none() && !dir.exists() {
            let said = format!("the workspace {} does not exist", dir.display());
            return Err(CaptainError::new(ErrorCode::NotFound, said)
                .with_hint("create it, or start the daemon with another CAPTAIN_WORKSPACE"));
        }
        if !dir.exists() {
            return Err(
                validation(format!("{} does not exist", dir.display())).with_hint(
                    "`capi repos` lists the repositories; `capi repo create <name>` makes a new one",
                ),
            );
        }
        // It is one, and git refuses it: made by a newer git, or owned by somebody else.
        let why = top.stderr.trim();
        if !why.is_empty() && pin_repo(&dir).is_ok() {
            let said = format!("{REFUSED} {}: {why}", dir.display());
            return Err(CaptainError::new(ErrorCode::Validation, said)
                .with_hint("run `git status` there; once that works, try again"));
        }
        if repo.is_none() {
            return Err(validation(format!(
                "workspace {} is not a git repository",
                self.d.workspace.display()
            ))
            .with_hint("give the top-level task the repository to work in: capi task set <id> --repo <directory under the workspace> --expect-version <v>"));
        }
        Err(validation(format!("{} is not a git repository", dir.display())).with_hint(
            "repo is a directory under the workspace, or an absolute path, holding a git repository",
        ))
    }

    /// The repository a worktree directory belongs to: its row, else a repository Captain knows
    /// (the workspace's, or one a row names) that has it registered. Never the one its `.git`
    /// file names: an agent writes that.
    pub(super) async fn repo_of_worktree(
        &self,
        path: &Path,
    ) -> Result<Option<String>, CaptainError> {
        let all = self.store().query(captain_core::Core::worktrees_all)?;
        if let Some(r) = all.iter().find(|w| Path::new(&w.path) == path) {
            return Ok(Some(r.repo.clone()));
        }
        if !exists(path) {
            return Ok(None);
        }
        let mut known: Vec<String> = all.into_iter().map(|w| w.repo).collect();
        if let Ok(ws) = self.resolve_repo(None).await {
            known.push(ws);
        }
        known.sort();
        known.dedup();
        Ok(known
            .into_iter()
            .find(|r| check_registered(path, Path::new(r)).is_ok()))
    }

    /// The default branch as it stands: origin's when the local one is only behind it, else the
    /// local one. Pull requests are merged on the host, and nobody pulls the person's checkout: work
    /// that started from it lacked what had just been merged and conflicted with it (12/23).
    pub async fn default_ref(&self, repo: &Path) -> String {
        let local = self.local_default_ref(repo).await;
        let Some(name) = local.strip_prefix("refs/heads/") else {
            return local;
        };
        let origin = self.remote_ref(repo, name).await;
        let count = ["rev-list", "--count", "--left-right"];
        let range = format!("{local}...{origin}");
        let apart = self.raw(repo, &[&count[..], &[&range]].concat()).await;
        // Commits only the person has are theirs to build on; both sides moved: as before.
        match apart.stdout.trim().split_once('\t') {
            Some(("0", behind)) if apart.code == 0 && behind != "0" => origin,
            _ => local,
        }
    }

    /// The default branch: origin/HEAD's name when set, else main/master, else the repository's
    /// `init.defaultBranch` or its only branch, else HEAD ([`NO_DEFAULT`]). Local first.
    pub async fn local_default_ref(&self, repo: &Path) -> String {
        let remote = format!("{}/", self.remote_name(repo).await);
        let head = format!("refs/remotes/{remote}HEAD");
        let head = self.raw(repo, &["symbolic-ref", "--quiet", &head]).await;
        let origin_head = head.stdout.trim();
        let origin_head = origin_head
            .strip_prefix("refs/remotes/")
            .unwrap_or(origin_head);
        let mut names = Vec::new();
        if head.code == 0 {
            names.push(
                origin_head
                    .strip_prefix(remote.as_str())
                    .unwrap_or(origin_head)
                    .to_owned(),
            );
        }
        names.extend(["main".to_owned(), "master".to_owned()]);
        for name in names {
            if self.branch_exists(repo, &name).await {
                return format!("refs/heads/{name}");
            }
        }
        // No such branch here: deleted, or never checked out.
        if head.code == 0 {
            return format!("refs/remotes/{origin_head}");
        }
        for name in ["main", "master"] {
            if self.on_origin(repo, name).await {
                return self.remote_ref(repo, name).await;
            }
        }
        self.other_default(repo)
            .await
            .unwrap_or_else(|| NO_DEFAULT.to_owned())
    }

    /// A default branch of another name (`trunk`, or a `main` renamed while a task ran). Not simply
    /// what is checked out: that can be the person's half-done feature.
    async fn other_default(&self, repo: &Path) -> Option<String> {
        let setting = self
            .raw(repo, &["config", "--get", "init.defaultBranch"])
            .await;
        let setting = setting.stdout.trim();
        if !setting.is_empty() {
            let r#ref = self.named_ref(repo, setting).await;
            if r#ref != setting {
                return Some(r#ref);
            }
        }
        let theirs = self.remote_ref(repo, "").await;
        let all = self
            .raw(
                repo,
                &[
                    "for-each-ref",
                    "--format=%(refname)",
                    "refs/heads",
                    theirs.trim_end_matches('/'),
                ],
            )
            .await;
        let mut names: Vec<&str> = all
            .stdout
            .lines()
            .filter_map(|l| {
                l.strip_prefix("refs/heads/")
                    .or_else(|| l.strip_prefix(theirs.as_str()))
            })
            .filter(|n| after_prefix(n).is_none() && *n != "HEAD")
            .collect();
        names.sort_unstable();
        names.dedup();
        match names.as_slice() {
            [only] => Some(self.named_ref(repo, only).await),
            _ => None,
        }
    }

    /// [`Self::default_sha`] after a look at origin, for work about to start. Offline, or with
    /// nothing there, it starts from what this repository knows.
    ///
    /// Where work goes out as a pull request it starts from origin's branch even if the person has
    /// commits of their own on theirs: those went to the host inside a task's PR without a word, and
    /// what was merged since was missing (real Claude, 12/24). The agent hears of them
    /// (`waited_for.rs`).
    pub(super) async fn fresh_default_sha(&self, repo: &Path) -> Result<String, CaptainError> {
        if !has_no_origin(self, repo).await? {
            let name = self.default_branch(repo).await;
            let onto = self.remote_ref(repo, &name).await;
            let spec = format!("+refs/heads/{name}:{onto}");
            let got = self.fetch(repo, &spec, Some(FETCH_TIMEOUT)).await;
            if got.code != 0 {
                tracing::warn!(
                    repo = %repo.display(),
                    why = got.stderr.trim(),
                    "could not look for newer work on origin"
                );
            }
            if self.local_origin_dir(repo).await.is_none() && self.on_origin(repo, &name).await {
                return self.g(repo, &["rev-parse", &onto]).await;
            }
        }
        match self.default_sha(repo).await {
            Err(_) => {
                self.first_commit(repo).await?;
                self.default_sha(repo).await
            }
            found => found,
        }
    }

    pub(super) async fn default_sha(&self, repo: &Path) -> Result<String, CaptainError> {
        let r#ref = self.default_ref(repo).await;
        let r = self
            .raw(
                repo,
                &[
                    "rev-parse",
                    "--verify",
                    "--quiet",
                    &format!("{ref}^{{commit}}"),
                ],
            )
            .await;
        if r.code != 0 {
            return Err(validation(format!(
                "{} has no commit on its default branch to start a worktree from",
                repo.display()
            ))
            .with_hint("make a first commit there, then start the task again"));
        }
        Ok(r.stdout.trim().to_owned())
    }

    /// [`Self::named_ref`], except for the default branch: that is the one new work starts from
    /// ([`Self::default_ref`]).
    pub async fn branch_ref(&self, repo: &Path, name: &str) -> String {
        if name == self.default_branch(repo).await {
            return self.default_ref(repo).await;
        }
        self.named_ref(repo, name).await
    }

    /// For `git log`: leaves out what `base` has, here or on origin. The two may have moved apart, and
    /// new work starts from origin's (`fresh_default_sha`): against the local one alone, what others
    /// had merged there counted as the task's own.
    pub async fn not_on(&self, repo: &Path, base: &str) -> Vec<String> {
        let mut out = vec![format!("^{}", self.branch_ref(repo, base).await)];
        if self.on_origin(repo, base).await {
            out.push(format!("^{}", self.remote_ref(repo, base).await));
        }
        out
    }

    /// `name` for git: a plain branch name means the tag when there is one of that name, and
    /// nothing at all when only origin has the branch.
    async fn named_ref(&self, repo: &Path, name: &str) -> String {
        if self.branch_exists(repo, name).await {
            return format!("refs/heads/{name}");
        }
        if self.on_origin(repo, name).await {
            return self.remote_ref(repo, name).await;
        }
        name.to_owned()
    }

    pub(super) async fn on_origin(&self, repo: &Path, name: &str) -> bool {
        let full = self.remote_ref(repo, name).await;
        let r = self
            .raw(repo, &["rev-parse", "--verify", "--quiet", &full])
            .await;
        r.code == 0
    }

    pub async fn branch_exists(&self, repo: &Path, name: &str) -> bool {
        self.raw(
            repo,
            &[
                "rev-parse",
                "--verify",
                "--quiet",
                &format!("refs/heads/{name}"),
            ],
        )
        .await
        .code
            == 0
    }

    /// The directory exists and is the top level of a git worktree (not a leftover folder).
    pub async fn is_worktree(&self, path: &Path) -> bool {
        self.stands(path).await.unwrap_or(false)
    }

    /// [`Worktrees::is_worktree`] for a caller that acts on a no: an error when git could not look.
    pub(super) async fn stands(&self, path: &Path) -> Result<bool, CaptainError> {
        if !exists(path) {
            return Ok(false);
        }
        if self.is_owned(path) {
            // Pinned, git reports the work tree it was given: ask whether the pin holds instead.
            if self.pin_worktree(path).is_err() {
                return Ok(false);
            }
            let r = self.raw(path, &["rev-parse", "--verify", "HEAD"]).await;
            hiccup::looked(path, &r)?;
            return Ok(r.code == 0);
        }
        let r = self.raw(path, &["rev-parse", "--show-toplevel"]).await;
        hiccup::looked(path, &r)?;
        let top = r.stdout.trim();
        Ok(r.code == 0 && !top.is_empty() && same_path(Path::new(top), path))
    }
}

/// What a tree's repository is checked for: an existing task's tree, or a top-level task about
/// to be created.
#[derive(Debug, Clone, Copy)]
pub enum RepoOf<'a> {
    Task(&'a str),
    New {
        title: &'a str,
        repo: Option<&'a str>,
        no_repo: bool,
    },
}

#[cfg(test)]
#[path = "newest_default_tests.rs"]
mod newest_default_tests;
