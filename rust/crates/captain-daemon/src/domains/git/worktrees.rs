//! One git worktree per task (issue #58, §19.3): `<worktreesDir>/<task>` on branch `captain/<task>`.
//! A top-level task's branch is cut from the default branch and is its tree's integration branch; a
//! subtask's is cut from its parent's, after every finished sibling has been merged into it, so a
//! task that waits on another starts with that work (Mac mini 12/16: without it, workers
//! cherry-picked from each other and no branch held the whole result). A run's cwd is its worktree.
//!
//! A tree without a repository (§15.2) runs in one plain directory where the root's worktree would
//! be, so trust, orphan scans and removal treat it like one.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use captain_core::domains::worktrees::{CommitsParams, MergedParams};
use captain_core::{
    CleanupItemKind, CleanupJob, RecordWorktreeParams, Task, TaskIntent, TaskTreeParams,
    WorktreeRecord,
};
use captain_protocol::{CaptainError, ErrorCode};
use serde::Serialize;
use serde_json::json;

use super::cmd::{GitOptions, GitPin, git, git_ok};
use crate::domain::BoxFuture;
use crate::domains::proc::Output;
use crate::store::Store;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum IntegrationMode {
    /// Subtasks are cut from their parent's branch and merged back into it (§19.3).
    #[default]
    Tree,
    /// Every task branch is cut from the default branch.
    Direct,
}

/// Why a finished subtask is not on its parent's branch yet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MergeProblem {
    pub task_id: String,
    pub parent_id: String,
    pub branch: String,
    pub into: String,
    /// Files both sides changed, when it is a conflict.
    pub conflicts: Vec<String>,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnsuredWorktree {
    pub path: String,
    pub branch: String,
    pub base_sha: String,
    pub created: bool,
}

/// Where a task runs (§15.2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TaskPlace {
    Git {
        path: String,
        branch: String,
        base_sha: String,
        repo: String,
    },
    Plain {
        path: String,
        root_id: String,
    },
}

impl TaskPlace {
    #[must_use]
    pub fn path(&self) -> &str {
        match self {
            Self::Git { path, .. } | Self::Plain { path, .. } => path,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DirtyDir {
    pub path: String,
    pub files: Vec<String>,
}

/// What a subtree's worktrees look like before an archive or delete (§5.9 preview).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SubtreeWorktrees {
    /// Directories still on disk.
    pub live: Vec<WorktreeRecord>,
    /// The subtree's repository; `None` when it has no worktree.
    pub repo: Option<String>,
    /// Live worktrees with uncommitted or untracked files.
    pub dirty: Vec<DirtyDir>,
    /// Task branches that still exist, split by whether the default branch contains them.
    pub merged: Vec<String>,
    pub unmerged: Vec<String>,
    /// The plain directory of a tree without a repository, when the subtree is that whole tree and
    /// the directory exists. Its files are the tree's only copy of the work.
    pub plain: Option<DirtyDir>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Repos {
    pub workspace: String,
    pub workspace_is_repo: bool,
    pub repos: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PurgeResult {
    pub target: String,
    pub error: Option<String>,
}

#[must_use]
pub fn branch_of(task_id: &str) -> String {
    format!("captain/{task_id}")
}

/// A trial variant's branch (§21.2): `captain/<task>-try-<k>`, beside the task's own branch rather
/// than under it, since git cannot hold `captain/<task>` and `captain/<task>/try-1` at once.
#[must_use]
pub fn is_trial_branch(name: &str) -> bool {
    let name = name.strip_prefix("refs/heads/").unwrap_or(name);
    name.strip_prefix("captain/")
        .and_then(|rest| rest.rsplit_once("-try-"))
        .is_some_and(|(task, k)| {
            !task.is_empty() && !k.is_empty() && k.bytes().all(|b| b.is_ascii_digit())
        })
}

/// A cleanup item for a task branch: the branch name alone is ambiguous across repositories.
#[must_use]
pub fn branch_target(repo: Option<&str>, branch: &str) -> String {
    repo.map_or_else(|| branch.to_owned(), |r| format!("{r}::{branch}"))
}

pub type OnRemoved = Arc<dyn Fn(PathBuf) -> BoxFuture<'static, ()> + Send + Sync>;
pub type OnMergeProblem = Arc<dyn Fn(&MergeProblem) + Send + Sync>;
pub type ModeOf = Arc<dyn Fn() -> IntegrationMode + Send + Sync>;

pub struct WorktreeDeps {
    pub store: Arc<Store>,
    /// The directory Captain works in (§15.1): a repository, or a directory of repositories that
    /// top-level tasks pick from with `repo`.
    pub workspace: PathBuf,
    /// ~/.captain/worktrees: the only place Captain creates or removes worktrees.
    pub worktrees_dir: PathBuf,
    pub git_env: Option<BTreeMap<String, String>>,
    /// A worktree directory is gone: drop what was granted for it (Claude trust, §8.2).
    pub on_removed: Option<OnRemoved>,
    /// `tree` unless config.json says `git.integration: "direct"`; read on each use.
    pub integration: Option<ModeOf>,
}

impl std::fmt::Debug for WorktreeDeps {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WorktreeDeps")
            .field("workspace", &self.workspace)
            .field("worktrees_dir", &self.worktrees_dir)
            .finish_non_exhaustive()
    }
}

type Locks = Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>;

pub struct Worktrees {
    d: WorktreeDeps,
    /// One ensure per task at a time: two runs started together must not both `worktree add`.
    ensuring: Locks,
    /// Merges into one parent branch run one at a time.
    merging: Locks,
    /// Told about a finished subtask that could not be merged (an ask, set at startup).
    on_merge_problem: OnceLock<OnMergeProblem>,
    reported: Mutex<HashSet<String>>,
}

impl std::fmt::Debug for Worktrees {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Worktrees")
            .field("workspace", &self.d.workspace)
            .field("worktrees_dir", &self.d.worktrees_dir)
            .finish_non_exhaustive()
    }
}

fn lock_for(locks: &Locks, key: &str) -> Arc<tokio::sync::Mutex<()>> {
    let mut m = locks.lock().unwrap_or_else(PoisonError::into_inner);
    // Drop locks nobody holds or waits for, so the map stays small.
    m.retain(|_, l| Arc::strong_count(l) > 1);
    Arc::clone(m.entry(key.to_owned()).or_default())
}

fn validation(msg: impl Into<String>) -> CaptainError {
    CaptainError::new(ErrorCode::Validation, msg)
}

fn internal(msg: impl Into<String>) -> CaptainError {
    CaptainError::new(ErrorCode::Internal, msg)
}

fn exists(path: &Path) -> bool {
    std::fs::metadata(path).is_ok()
}

fn same_path(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(x), Ok(y)) => x == y,
        _ => false,
    }
}

fn mkdir_private(path: &Path) -> Result<(), CaptainError> {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)
        .map_err(|e| internal(format!("mkdir {}: {e}", path.display())))
}

impl Worktrees {
    #[must_use]
    pub fn new(deps: WorktreeDeps) -> Arc<Self> {
        Arc::new(Self {
            d: deps,
            ensuring: Mutex::default(),
            merging: Mutex::default(),
            on_merge_problem: OnceLock::new(),
            reported: Mutex::default(),
        })
    }

    /// Set once at startup.
    pub fn set_on_merge_problem(&self, f: OnMergeProblem) {
        let _ = self.on_merge_problem.set(f);
    }

    #[must_use]
    pub fn workspace(&self) -> &Path {
        &self.d.workspace
    }

    /// The options git runs with in `cwd`, for every git caller (code.*, ship): pinned to the
    /// repository the daemon recorded when `cwd` is a task's directory or a repository's top level.
    #[must_use]
    pub fn git_options(&self, cwd: &Path) -> GitOptions {
        GitOptions {
            env: self.d.git_env.clone(),
            pin: self.pin_for(cwd),
            ..GitOptions::default()
        }
    }

    /// We pin rather than check the `.git` and `commondir` files and refuse: a check reads files
    /// the agent can rewrite between the check and git's own read, a pin never reads them.
    fn pin_for(&self, cwd: &Path) -> Option<GitPin> {
        if self.is_owned(cwd) {
            return Some(self.pin_worktree(cwd).unwrap_or_else(GitPin::Refused));
        }
        // A directory the person named (the workspace, a task's `repo`): its own `.git`.
        pin_repo(cwd).ok()
    }

    /// A task directory's repository comes from its worktree row, never from the directory.
    fn pin_worktree(&self, path: &Path) -> Result<GitPin, String> {
        let task_id = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        if let Some(rec) = self
            .record_of(&task_id)
            .map_err(|e| e.body.message)?
            .filter(|r| Path::new(&r.path) == path)
        {
            let repo = Path::new(&rec.repo);
            return match self.picked_admin_name(&task_id) {
                // A picked trial variant moved here: git still knows it by its first name.
                Some(alt) if pin_worktree(repo, path).is_err() => {
                    pin_worktree_as(repo, path, std::ffi::OsStr::new(&alt))
                }
                _ => pin_worktree(repo, path),
            };
        }
        // A trial variant's worktree (§21.2): recorded on its trial, not as a task's.
        if let Some(repo) = self.trial_variant_repo(&task_id, path) {
            return pin_worktree(Path::new(&repo), path);
        }
        Err("no task worktree is recorded there".to_owned())
    }

    /// The admin name of a picked variant's worktree, now the task's: `<task>-try-<k>`.
    fn picked_admin_name(&self, task_id: &str) -> Option<String> {
        let trials = self.store().query(|c| c.trials_of_task(task_id)).ok()?;
        trials
            .iter()
            .find(|t| t.trial.state == captain_core::TrialState::Picked)
            .and_then(|t| t.trial.picked_variant)
            .map(|k| format!("{task_id}-try-{k}"))
    }

    /// The repository of the trial variant whose worktree `name` (`<task>-try-<k>`) is at `path`:
    /// the task's recorded one, else its tree's as configured. Never read from the directory.
    fn trial_variant_repo(&self, name: &str, path: &Path) -> Option<String> {
        let (task_id, k) = name.rsplit_once("-try-")?;
        if k.is_empty() || !k.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let trials = self.store().query(|c| c.trials_of_task(task_id)).ok()?;
        let known = trials
            .iter()
            .flat_map(|t| &t.variants)
            .any(|v| Path::new(&v.worktree_path) == path);
        if !known {
            return None;
        }
        if let Ok(Some(rec)) = self.record_of(task_id) {
            return Some(rec.repo);
        }
        let root = self.root_of(task_id).ok()?;
        if root.no_repo {
            return None;
        }
        let dir = match root.repo.as_deref() {
            None => self.d.workspace.clone(),
            Some(r) if r.starts_with('/') => PathBuf::from(r),
            Some(r) => self.d.workspace.join(r),
        };
        pin_repo(&dir).ok()?;
        Some(dir.to_string_lossy().into_owned())
    }

    async fn g(&self, cwd: &Path, args: &[&str]) -> Result<String, CaptainError> {
        Ok(Box::pin(git_ok(cwd, args, &self.git_options(cwd))).await?)
    }

    async fn raw(&self, cwd: &Path, args: &[&str]) -> Output {
        Box::pin(git(cwd, args, &self.git_options(cwd))).await
    }

    fn store(&self) -> &Store {
        &self.d.store
    }

    fn task(&self, id: &str) -> Result<Task, CaptainError> {
        Ok(self.store().query(|c| c.task_get(id))?.task.task)
    }

    fn record_of(&self, task_id: &str) -> Result<Option<WorktreeRecord>, CaptainError> {
        self.store().query(|c| c.worktree_for_task(task_id))
    }

    /// The repository's common git directory for a working directory, absolute; `None` outside a
    /// repository. The agent sandbox needs it: a worktree commits into it (§22.2). Pinned, so an
    /// agent that rewrote its `.git` file cannot choose the next run's writable directory.
    pub async fn common_dir(&self, cwd: &Path) -> Option<String> {
        let r = self
            .raw(
                cwd,
                &["rev-parse", "--path-format=absolute", "--git-common-dir"],
            )
            .await;
        let dir = r.stdout.trim();
        (r.code == 0 && !dir.is_empty()).then(|| dir.to_owned())
    }

    /// The git directory of `origin` when it is a repository on this disk (a path or file:// URL),
    /// absolute; `None` for a network remote or none. A worker's `git push` writes into it.
    pub async fn local_origin_dir(&self, cwd: &Path) -> Option<String> {
        let r = self
            .raw(cwd, &["remote", "get-url", "--push", "origin"])
            .await;
        let url = r.stdout.trim();
        if r.code != 0 || url.is_empty() {
            return None;
        }
        let path = if let Some(rest) = url.strip_prefix("file://") {
            percent_decode(rest)
        } else if url.starts_with('/') {
            url.to_owned()
        } else {
            return None;
        };
        let dir = self
            .raw(
                Path::new(&path),
                &["rev-parse", "--path-format=absolute", "--git-common-dir"],
            )
            .await;
        let out = dir.stdout.trim();
        if dir.code != 0 || out.is_empty() {
            return None;
        }
        // Seatbelt matches real paths: /tmp is /private/tmp on macOS.
        Some(
            std::fs::canonicalize(out)
                .map_or_else(|_| out.to_owned(), |p| p.to_string_lossy().into_owned()),
        )
    }

    #[must_use]
    pub fn path_for(&self, task_id: &str) -> String {
        self.d
            .worktrees_dir
            .join(task_id)
            .to_string_lossy()
            .into_owned()
    }

    /// A direct child of the worktrees directory.
    #[must_use]
    pub fn is_owned(&self, path: &Path) -> bool {
        path.strip_prefix(&self.d.worktrees_dir).is_ok_and(|rel| {
            let mut c = rel.components();
            matches!(c.next(), Some(std::path::Component::Normal(_))) && c.next().is_none()
        })
    }

    /// The top-level task of a task's tree.
    fn root_of(&self, task_id: &str) -> Result<Task, CaptainError> {
        let mut task = self.task(task_id)?;
        while let Some(parent) = task.parent_id.clone() {
            task = self.task(&parent)?;
        }
        Ok(task)
    }

    /// Every directory the task's tree runs agents in, made or not: its plain directory, or the
    /// worktree of each of its tasks still to be finished.
    pub fn tree_dirs(&self, task_id: &str) -> Result<Vec<String>, CaptainError> {
        let root = self.root_of(task_id)?;
        if root.no_repo {
            return Ok(vec![self.path_for(&root.id)]);
        }
        let tree = self.store().query(|c| {
            c.task_tree(&TaskTreeParams {
                root_id: Some(root.id.clone()),
                ..TaskTreeParams::default()
            })
        })?;
        Ok(tree
            .nodes
            .iter()
            .filter(|n| {
                n.task.id == task_id
                    || !matches!(n.task.intent, TaskIntent::Done | TaskIntent::Cancelled)
            })
            .map(|n| self.path_for(&n.task.id))
            .collect())
    }

    /// The task's tree works in no repository (§15.2).
    pub fn is_plain(&self, task_id: &str) -> Result<bool, CaptainError> {
        Ok(self.root_of(task_id)?.no_repo)
    }

    /// Where a task runs, made if missing: its worktree, or its tree's plain directory.
    pub async fn place(&self, task_id: &str) -> Result<TaskPlace, CaptainError> {
        let root = self.root_of(task_id)?;
        if !root.no_repo {
            let w = self.ensure(task_id).await?;
            let repo = self.repo_for(Some(task_id)).await?;
            return Ok(TaskPlace::Git {
                path: w.path,
                branch: w.branch,
                base_sha: w.base_sha,
                repo,
            });
        }
        let path = self.path_for(&root.id);
        mkdir_private(&self.d.worktrees_dir)?;
        mkdir_private(Path::new(&path))?;
        Ok(TaskPlace::Plain {
            path,
            root_id: root.id,
        })
    }

    pub fn ensure<'a>(
        &'a self,
        task_id: &'a str,
    ) -> BoxFuture<'a, Result<EnsuredWorktree, CaptainError>> {
        Box::pin(async move {
            if self.is_plain(task_id)? {
                // Every git caller must go through place() for such a tree; this one did not.
                return Err(validation(format!(
                    "task {task_id}'s tree works in no repository"
                )));
            }
            let lock = lock_for(&self.ensuring, task_id);
            let _held = lock.lock().await;
            self.do_ensure(task_id).await
        })
    }

    async fn do_ensure(&self, task_id: &str) -> Result<EnsuredWorktree, CaptainError> {
        let rec = self.record_of(task_id)?;
        let path = self.path_for(task_id);
        let branch = branch_of(task_id);
        if let Some(r) = &rec
            && r.removed_at.is_none()
            && self.is_worktree(Path::new(&r.path)).await
        {
            return Ok(EnsuredWorktree {
                path: r.path.clone(),
                branch: r.branch.clone(),
                base_sha: r.base_sha.clone(),
                created: false,
            });
        }
        let repo = match &rec {
            Some(r) => r.repo.clone(),
            None => self.repo_for(Some(task_id)).await?,
        };
        let repo_p = Path::new(&repo);
        // A worktree directory deleted by hand leaves a registration that blocks `worktree add`.
        self.g(repo_p, &["worktree", "prune"]).await?;
        clear_stale_dir(Path::new(&path))?;
        mkdir_private(&self.d.worktrees_dir)?;
        let base_sha = if self.branch_exists(repo_p, &branch).await {
            // Unarchived (or the row was lost): the branch holds the task's work.
            let sha = match &rec {
                Some(r) => r.base_sha.clone(),
                None => {
                    self.g(repo_p, &["rev-parse", &format!("refs/heads/{branch}")])
                        .await?
                }
            };
            self.g(repo_p, &["worktree", "add", "--quiet", &path, &branch])
                .await?;
            sha
        } else {
            let sha = self.cut_point(&repo, task_id).await?;
            self.g(
                repo_p,
                &["worktree", "add", "--quiet", "-b", &branch, &path, &sha],
            )
            .await?;
            sha
        };
        // git names the admin directory after the path, with a number added when the name is
        // taken (an agent can make `<common>/worktrees/<future task>`): every later call pins
        // the plain name, so it must be this worktree's.
        if let Err(e) = check_registered(Path::new(&path), repo_p) {
            let _ = self
                .raw(repo_p, &["worktree", "remove", "--force", &path])
                .await;
            return Err(CaptainError::new(ErrorCode::Conflict, e));
        }
        let p = RecordWorktreeParams {
            task_id: task_id.to_owned(),
            repo: repo.clone(),
            path: path.clone(),
            branch: branch.clone(),
            base_sha: base_sha.clone(),
        };
        self.store()
            .command_as("system", |c, ctx| c.worktree_record(ctx, &p))?;
        tracing::info!(task_id, path, branch, base_sha, "worktree ready");
        Ok(EnsuredWorktree {
            path,
            branch,
            base_sha,
            created: true,
        })
    }

    #[must_use]
    pub fn mode(&self) -> IntegrationMode {
        self.d
            .integration
            .as_ref()
            .map_or(IntegrationMode::Tree, |f| f())
    }

    /// Where a new task branch starts: its parent's branch with finished siblings merged in.
    async fn cut_point(&self, repo: &str, task_id: &str) -> Result<String, CaptainError> {
        let task = self.task(task_id)?;
        let Some(parent_id) = task
            .parent_id
            .filter(|_| self.mode() == IntegrationMode::Tree)
        else {
            return self.default_sha(Path::new(repo)).await;
        };
        let parent = self.ensure(&parent_id).await?;
        self.integrate(&parent_id).await?;
        self.g(
            Path::new(repo),
            &["rev-parse", &format!("refs/heads/{}", parent.branch)],
        )
        .await
    }

    /// Merge every finished (done) child of `parent_id` that is not on the parent's branch yet, in
    /// its worktree, one merge commit each (§19.3). A conflict is aborted and reported, never
    /// resolved here.
    pub fn integrate<'a>(
        &'a self,
        parent_id: &'a str,
    ) -> BoxFuture<'a, Result<Vec<MergeProblem>, CaptainError>> {
        Box::pin(async move {
            let lock = lock_for(&self.merging, parent_id);
            let _held = lock.lock().await;
            self.do_integrate(parent_id).await
        })
    }

    async fn do_integrate(&self, parent_id: &str) -> Result<Vec<MergeProblem>, CaptainError> {
        if self.mode() == IntegrationMode::Direct {
            return Ok(Vec::new());
        }
        let all = self.store().query(captain_core::Core::worktrees_all)?;
        let mut children = Vec::new();
        for w in all {
            let t = self.task(&w.task_id)?;
            if t.parent_id.as_deref() == Some(parent_id) && t.intent == TaskIntent::Done {
                children.push((w, t));
            }
        }
        if children.is_empty() {
            return Ok(Vec::new());
        }
        let parent = self.ensure(parent_id).await?;
        let repo = self.repo_for(Some(parent_id)).await?;
        let repo_p = Path::new(&repo);
        let parent_path = Path::new(&parent.path);
        let mut problems = Vec::new();
        for (child, task) in children {
            if !self.branch_exists(repo_p, &child.branch).await {
                continue;
            }
            let contained = self
                .raw(
                    repo_p,
                    &[
                        "merge-base",
                        "--is-ancestor",
                        &format!("refs/heads/{}", child.branch),
                        &format!("refs/heads/{}", parent.branch),
                    ],
                )
                .await;
            if contained.code == 0 {
                continue;
            }
            match self
                .merge_one(parent_path, &child.branch, &task.title)
                .await
            {
                None => {
                    let sha = self.g(parent_path, &["rev-parse", "HEAD"]).await?;
                    let p = MergedParams {
                        task_id: child.task_id.clone(),
                        merged_sha: sha.clone(),
                    };
                    self.store()
                        .command_as("system", |c, ctx| c.worktree_merged(ctx, &p))?;
                    tracing::info!(
                        task = child.task_id,
                        into = parent.branch,
                        sha,
                        "subtask merged into its parent branch"
                    );
                }
                Some((conflicts, detail)) => {
                    let p = MergeProblem {
                        task_id: child.task_id.clone(),
                        parent_id: parent_id.to_owned(),
                        branch: child.branch.clone(),
                        into: parent.branch.clone(),
                        conflicts,
                        detail,
                    };
                    let head = self
                        .g(
                            repo_p,
                            &["rev-parse", &format!("refs/heads/{}", child.branch)],
                        )
                        .await?;
                    let into = self
                        .g(
                            repo_p,
                            &["rev-parse", &format!("refs/heads/{}", parent.branch)],
                        )
                        .await?;
                    let key = format!("{}:{head}:{into}", child.task_id);
                    let fresh = self
                        .reported
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .insert(key);
                    if fresh && let Some(f) = self.on_merge_problem.get() {
                        f(&p);
                    }
                    problems.push(p);
                }
            }
        }
        Ok(problems)
    }

    /// One `git merge --no-ff`; `None` when it merged, else the conflicting files and git's output
    /// (the merge is aborted).
    async fn merge_one(
        &self,
        cwd: &Path,
        branch: &str,
        title: &str,
    ) -> Option<(Vec<String>, String)> {
        // The person's identity when git has one, else a plain Captain one: the merge must not
        // fail for want of user.name on a fresh machine.
        let ident = self.raw(cwd, &["var", "GIT_COMMITTER_IDENT"]).await;
        let mut args: Vec<String> = if ident.code == 0 {
            vec![]
        } else {
            [
                "-c",
                "user.name=Captain",
                "-c",
                "user.email=captain@localhost",
            ]
            .map(str::to_owned)
            .to_vec()
        };
        args.extend([
            "merge".into(),
            "--no-ff".into(),
            "--no-edit".into(),
            "-m".into(),
            format!("Merge {branch}: {title}"),
            format!("refs/heads/{branch}"),
        ]);
        let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
        let r = self.raw(cwd, &arg_refs).await;
        if r.code == 0 {
            return None;
        }
        let unmerged = self
            .raw(cwd, &["diff", "--name-only", "--diff-filter=U"])
            .await;
        let conflicts = unmerged
            .stdout
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(str::to_owned)
            .collect();
        let merging = self
            .raw(cwd, &["rev-parse", "--verify", "--quiet", "MERGE_HEAD"])
            .await;
        if merging.code == 0 {
            self.raw(cwd, &["merge", "--abort"]).await;
        }
        Some((
            conflicts,
            format!("{}{}", r.stdout, r.stderr).trim().to_owned(),
        ))
    }

    /// Record the commits on a task's own line of work: first-parent, without merges, from its
    /// base. On a parent's branch that leaves its own commits, not the subtasks merged into it.
    pub async fn scan_commits(
        &self,
        task_id: &str,
        run_id: Option<&str>,
    ) -> Result<i64, CaptainError> {
        let Some(rec) = self.live_record(task_id).await? else {
            return Ok(0);
        };
        let r = self
            .raw(
                Path::new(&rec.path),
                &[
                    "rev-list",
                    "--reverse",
                    "--first-parent",
                    "--no-merges",
                    &format!("{}..HEAD", rec.base_sha),
                ],
            )
            .await;
        if r.code != 0 {
            return Ok(0);
        }
        let shas: Vec<String> = r
            .stdout
            .lines()
            .map(str::trim)
            .filter(|l| is_sha(l))
            .map(str::to_owned)
            .collect();
        if shas.is_empty() {
            return Ok(0);
        }
        let p = CommitsParams {
            task_id: task_id.to_owned(),
            run_id: run_id.map(str::to_owned),
            shas,
        };
        Ok(self
            .store()
            .command_as("system", |c, ctx| c.task_commits_scanned(ctx, &p))?
            .added)
    }

    async fn live_record(&self, task_id: &str) -> Result<Option<WorktreeRecord>, CaptainError> {
        Ok(match self.record_of(task_id)? {
            Some(r) if r.removed_at.is_none() && self.is_worktree(Path::new(&r.path)).await => {
                Some(r)
            }
            _ => None,
        })
    }

    /// The task worktree's HEAD, or `None` without a live worktree.
    pub async fn head(&self, task_id: &str) -> Result<Option<String>, CaptainError> {
        let Some(rec) = self.live_record(task_id).await? else {
            return Ok(None);
        };
        let r = self.raw(Path::new(&rec.path), &["rev-parse", "HEAD"]).await;
        Ok((r.code == 0).then(|| r.stdout.trim().to_owned()))
    }

    /// What a verifier must not change: for a worktree, HEAD and `git status --porcelain`; for a
    /// plain directory, every file's path, size and modification time.
    pub async fn state_of(&self, place: &TaskPlace) -> String {
        match place {
            TaskPlace::Git { path, .. } => self.state(Path::new(path)).await,
            TaskPlace::Plain { path, .. } => plain_state(Path::new(path)),
        }
    }

    /// Undo what a verifier changed in a worktree, given `before` from [`Worktrees::state_of`]
    /// (#175: `xxd a b` overwrote b). Only paths that were clean before are touched, so a worker's
    /// uncommitted work is never thrown away; a moved HEAD or a path that was already dirty is left
    /// for the person. True when the worktree is back to `before`.
    pub async fn restore(&self, place: &TaskPlace, before: &str) -> bool {
        let TaskPlace::Git { path, .. } = place else {
            return false;
        };
        let dir = Path::new(path);
        let now = self.state(dir).await;
        if now == before {
            return true;
        }
        let mut was = before.split('\n');
        let mut is = now.split('\n');
        if was.next() != is.next() {
            return false;
        }
        let was: Vec<&str> = was.filter(|l| !l.is_empty()).collect();
        let path_of = |line: &str| -> String {
            line.get(3..)
                .unwrap_or("")
                .split('\t')
                .next()
                .unwrap_or("")
                .to_owned()
        };
        let dirty_before: HashSet<String> = was.iter().map(|l| path_of(l)).collect();
        let mut tracked = Vec::new();
        let mut untracked = Vec::new();
        for line in is.filter(|l| !l.is_empty() && !was.contains(l)) {
            let p = path_of(line);
            // A rename, a path dirty before, or one outside the tree: not ours to undo.
            if p.contains(" -> ")
                || p.starts_with('"')
                || dirty_before.contains(&p)
                || p.starts_with("..")
            {
                return false;
            }
            if line.starts_with("??") {
                untracked.push(p);
            } else {
                tracked.push(p);
            }
        }
        if !tracked.is_empty() {
            let mut args = vec!["checkout", "HEAD", "--"];
            args.extend(tracked.iter().map(String::as_str));
            if self.raw(dir, &args).await.code != 0 {
                return false;
            }
        }
        for p in untracked {
            let full = dir.join(&p);
            let _ = if full.is_dir() {
                std::fs::remove_dir_all(&full)
            } else {
                std::fs::remove_file(&full)
            };
        }
        self.state(dir).await == before
    }

    /// HEAD and `git status --porcelain` (ignored files left out). Each dirty file also carries its
    /// content hash: a file already modified stays ` M` whatever is appended to it, so status alone
    /// missed a verifier's edit to it (#177).
    pub async fn state(&self, path: &Path) -> String {
        let head = self.raw(path, &["rev-parse", "HEAD"]).await;
        let mut args = self.no_filters(path).await;
        args.extend(["status", "--porcelain", "--untracked-files=all"].map(str::to_owned));
        let status = self.raw(path, &refs(&args)).await;
        let lines: Vec<&str> = status
            .stdout
            .split('\n')
            .filter(|l| !l.is_empty())
            .collect();
        let hashable: Vec<&str> = lines
            .iter()
            .filter(|l| !is_deletion(l))
            .filter_map(|l| status_path(l))
            .take(HASHED_PATHS_LIMIT)
            .collect();
        let mut hashes: HashMap<&str, String> = HashMap::new();
        for batch in hashable.chunks(HASH_BATCH) {
            let mut args = vec!["hash-object", "--no-filters", "--"];
            args.extend(batch.iter().copied());
            let r = self.raw(path, &args).await;
            if r.code == 0 {
                for (p, h) in batch
                    .iter()
                    .zip(r.stdout.split('\n').filter(|h| !h.is_empty()))
                {
                    hashes.insert(p, h.to_owned());
                }
                continue;
            }
            // One path git can't hash (gone since status, or a link to a directory) fails the
            // whole call; the TS daemon then compared every file by status alone, so an append to
            // an already modified file slipped past. Hash the rest one by one instead.
            for p in batch {
                let r = self
                    .raw(path, &["hash-object", "--no-filters", "--", p])
                    .await;
                if r.code == 0 {
                    hashes.insert(p, r.stdout.trim().to_owned());
                }
            }
        }
        let mut out = format!("{}\n", head.stdout.trim());
        for l in lines {
            out.push_str(l);
            if let Some(h) = status_path(l).and_then(|p| hashes.get(p)) {
                out.push('\t');
                out.push_str(h);
            }
            out.push('\n');
        }
        out
    }

    /// The repository a task's tree works in (§15.1): where its worktree was made, else its
    /// top-level task's `repo` resolved against the workspace. `None`: the workspace itself.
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

    /// The workspace and the repositories directly under it (system.repos).
    pub async fn repos(&self) -> Repos {
        let ws = &self.d.workspace;
        let mut names: Vec<String> = std::fs::read_dir(ws)
            .map(|rd| {
                rd.filter_map(Result::ok)
                    .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
                    .map(|e| e.file_name().to_string_lossy().into_owned())
                    .filter(|n| !n.starts_with('.'))
                    .collect()
            })
            .unwrap_or_default();
        names.sort();
        let mut repos = Vec::new();
        for name in names {
            if self.is_repo(&ws.join(&name)).await {
                repos.push(name);
            }
        }
        Repos {
            workspace: ws.to_string_lossy().into_owned(),
            workspace_is_repo: self.is_repo(ws).await,
            repos,
        }
    }

    async fn is_repo(&self, dir: &Path) -> bool {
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
        if repo.is_none() {
            return Err(validation(format!(
                "workspace {} is not a git repository",
                self.d.workspace.display()
            ))
            .with_hint("give the top-level task the repository to work in: capi task set <id> --repo <directory under the workspace>"));
        }
        Err(validation(format!("{} is not a git repository", dir.display())).with_hint(
            "repo is a directory under the workspace, or an absolute path, holding a git repository",
        ))
    }

    /// The repository a worktree directory belongs to: its row, else a repository Captain knows
    /// (the workspace's, or one a row names) that has it registered. Never the one its `.git`
    /// file names: an agent writes that.
    async fn repo_of_worktree(&self, path: &Path) -> Result<Option<String>, CaptainError> {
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

    /// The default branch: origin/HEAD's name when set, else main/master, else HEAD. Local first.
    pub async fn default_ref(&self, repo: &Path) -> String {
        let head = self
            .raw(
                repo,
                &[
                    "symbolic-ref",
                    "--quiet",
                    "--short",
                    "refs/remotes/origin/HEAD",
                ],
            )
            .await;
        let origin_head = head.stdout.trim();
        let mut names = Vec::new();
        if head.code == 0 {
            names.push(
                origin_head
                    .strip_prefix("origin/")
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
        if head.code == 0 {
            return origin_head.to_owned();
        }
        "HEAD".to_owned()
    }

    async fn default_sha(&self, repo: &Path) -> Result<String, CaptainError> {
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
            )));
        }
        Ok(r.stdout.trim().to_owned())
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
        if !exists(path) {
            return false;
        }
        if self.is_owned(path) {
            // Pinned, git reports the work tree it was given: ask whether the pin holds instead.
            return self.pin_worktree(path).is_ok()
                && self
                    .raw(path, &["rev-parse", "--verify", "HEAD"])
                    .await
                    .code
                    == 0;
        }
        let r = self.raw(path, &["rev-parse", "--show-toplevel"]).await;
        r.code == 0 && !r.stdout.trim().is_empty() && same_path(Path::new(r.stdout.trim()), path)
    }

    /// `-c` overrides that switch off every filter driver configured, for calls that only read a
    /// working tree (status). Checkout and merge keep them: they are the person's own (LFS), from
    /// the config the pin makes git read.
    pub async fn no_filters(&self, cwd: &Path) -> Vec<String> {
        let r = self
            .raw(
                cwd,
                &["config", "--name-only", "--get-regexp", "^filter\\."],
            )
            .await;
        filter_overrides(&r.stdout)
    }

    /// Uncommitted and untracked files in a worktree; empty when it is gone.
    pub async fn dirty_files(&self, path: &Path) -> Result<Vec<String>, CaptainError> {
        if !exists(path) {
            return Ok(Vec::new());
        }
        let mut args = self.no_filters(path).await;
        args.extend(["status", "--porcelain=v1", "--untracked-files=all"].map(str::to_owned));
        let out = self.g(path, &refs(&args)).await?;
        Ok(if out.is_empty() {
            Vec::new()
        } else {
            out.lines()
                .map(|l| l.get(3..).unwrap_or("").to_owned())
                .collect()
        })
    }

    pub async fn inspect(&self, task_ref: &str) -> Result<SubtreeWorktrees, CaptainError> {
        let recs = self.store().query(|c| c.worktrees_in_subtree(task_ref))?;
        let mut out = SubtreeWorktrees::default();
        let task = self.task(task_ref)?;
        let own = self.path_for(&task.id);
        if task.parent_id.is_none() && task.no_repo && exists(Path::new(&own)) {
            out.plain = Some(DirtyDir {
                files: plain_files(Path::new(&own), 20),
                path: own,
            });
        }
        let Some(first) = recs.first() else {
            return Ok(out);
        };
        // A tree has one repository (core refuses changing it once a worktree exists).
        let repo = first.repo.clone();
        out.repo = Some(repo.clone());
        let repo_p = Path::new(&repo);
        let base = self.default_ref(repo_p).await;
        // A subtask's branch merged into its parent's branch is safe to drop with it: the parent
        // keeps those commits (#255: "2 个分支未合并" after the daemon had merged both).
        let mut bases = vec![base];
        let parent_wt = match &task.parent_id {
            Some(parent) => self.record_of(parent)?,
            None => None,
        };
        if let Some(pw) = parent_wt
            && self.branch_exists(repo_p, &pw.branch).await
        {
            bases.push(format!("refs/heads/{}", pw.branch));
        }
        for w in recs {
            if w.removed_at.is_none() && exists(Path::new(&w.path)) {
                let files = self.dirty_files(Path::new(&w.path)).await?;
                if !files.is_empty() {
                    out.dirty.push(DirtyDir {
                        path: w.path.clone(),
                        files,
                    });
                }
                out.live.push(w.clone());
            }
            if !self.branch_exists(repo_p, &w.branch).await {
                continue;
            }
            let mut merged = false;
            for b in &bases {
                let anc = self
                    .raw(
                        repo_p,
                        &[
                            "merge-base",
                            "--is-ancestor",
                            &format!("refs/heads/{}", w.branch),
                            b,
                        ],
                    )
                    .await;
                if anc.code == 0 {
                    merged = true;
                    break;
                }
            }
            if merged {
                out.merged.push(w.branch);
            } else {
                out.unmerged.push(w.branch);
            }
        }
        Ok(out)
    }

    /// Refuse unless clean or forced (§5.9): uncommitted work is never removed silently.
    pub fn refuse_dirty(state: &SubtreeWorktrees, force: bool) -> Result<(), CaptainError> {
        if force || state.dirty.is_empty() {
            return Ok(());
        }
        let paths: Vec<&str> = state.dirty.iter().map(|d| d.path.as_str()).collect();
        Err(CaptainError::new(
            ErrorCode::Forbidden,
            format!(
                "{} worktree(s) have uncommitted changes: {}",
                state.dirty.len(),
                paths.join(", ")
            ),
        )
        .with_hint("commit or stash them, or pass --force to remove them anyway")
        .with_data(json!({ "dirtyWorktrees": state.dirty })))
    }

    fn require_owned(&self, path: &Path) -> Result<(), CaptainError> {
        if self.is_owned(path) {
            Ok(())
        } else {
            Err(internal(format!(
                "{} is not under {}",
                path.display(),
                self.d.worktrees_dir.display()
            )))
        }
    }

    async fn removed(&self, path: &Path) {
        if let Some(f) = &self.d.on_removed {
            f(path.to_path_buf()).await;
        }
    }

    /// Remove a tree's plain directory (§15.2): no git is involved, whatever encloses it.
    pub async fn remove_plain(&self, path: &Path) -> Result<(), CaptainError> {
        self.require_owned(path)?;
        remove_all(path)?;
        self.removed(path).await;
        tracing::info!(path = %path.display(), "plain directory removed");
        Ok(())
    }

    /// The repository a task's tree works in, for showing it (task.delete --dry-run): `None` for
    /// a tree without one, or when its repository doesn't resolve.
    pub async fn repo_of_tree(&self, task_id: &str) -> Result<Option<String>, CaptainError> {
        let root = self.root_of(task_id)?;
        if root.no_repo {
            return Ok(None);
        }
        Ok(self.resolve_repo(root.repo.as_deref()).await.ok())
    }

    /// A task's tree's plain directory, when the tree works in no repository; not made here.
    pub fn plain_path_of(&self, task_id: &str) -> Result<Option<String>, CaptainError> {
        let root = self.root_of(task_id)?;
        Ok(root.no_repo.then(|| self.path_for(&root.id)))
    }

    /// Files under a plain directory, relative and sorted, at most `limit` (code.tree).
    #[must_use]
    pub fn list_plain(path: &Path, limit: usize) -> Vec<String> {
        plain_files(path, limit)
    }

    /// `path` is the plain directory of a tree without a repository (§15.2).
    #[must_use]
    pub fn is_plain_path(&self, path: &Path) -> bool {
        self.is_owned(path)
            && path
                .file_name()
                .is_some_and(|n| self.is_plain_dir_of(&n.to_string_lossy()))
    }

    /// Remove one worktree directory (archive or a delete's cleanup). The branch stays.
    pub async fn remove(&self, path: &Path, force: bool) -> Result<(), CaptainError> {
        self.require_owned(path)?;
        let Some(repo) = self.repo_of_worktree(path).await? else {
            // Neither a row nor git knows it: only a directory is left.
            remove_all(path)?;
            self.removed(path).await;
            return Ok(());
        };
        let repo_p = Path::new(&repo);
        if exists(path) {
            let p = path.to_string_lossy();
            let mut args = vec!["worktree", "remove"];
            if force {
                args.push("--force");
            }
            args.push(&p);
            let r = self.raw(repo_p, &args).await;
            if r.code != 0 && exists(path) {
                return Err(CaptainError::new(
                    ErrorCode::Conflict,
                    format!("git could not remove {p}: {}", r.stderr.trim()),
                ));
            }
        }
        self.g(repo_p, &["worktree", "prune"]).await?;
        self.removed(path).await;
        tracing::info!(path = %path.display(), "worktree removed");
        Ok(())
    }

    /// Archive: every live worktree of the subtree goes; rows stay with their branches.
    pub async fn remove_subtree(
        &self,
        state: &SubtreeWorktrees,
        force: bool,
    ) -> Result<usize, CaptainError> {
        for w in &state.live {
            self.remove(Path::new(&w.path), force).await?;
            self.store()
                .command_as("system", |c, ctx| c.worktree_removed(ctx, &w.task_id))?;
        }
        Ok(state.live.len())
    }

    /// `<repo>::<branch>` from [`branch_target`], or a bare branch name of the workspace's
    /// repository.
    pub async fn delete_branch(&self, target: &str) -> Result<(), CaptainError> {
        let (repo, name) = match target.rsplit_once("::") {
            Some((r, n)) => (r.to_owned(), n),
            None => (self.repo_for(None).await?, target),
        };
        let repo_p = Path::new(&repo);
        if !self.branch_exists(repo_p, name).await {
            return Ok(());
        }
        self.g(repo_p, &["branch", "-D", name]).await?;
        Ok(())
    }

    /// Trial pick (§21.6): the picked variant's work becomes the task's own. Its worktree moves to
    /// the task's path (or is re-made there from its branch when it was already removed) and its
    /// branch is renamed to `captain/<task>`, so integration, the code view and shipping see an
    /// ordinary task. A task worktree or branch that holds work of its own is never replaced.
    /// Repeating a pick that already went through changes nothing.
    pub async fn adopt_variant(
        &self,
        task_id: &str,
        from_path: &Path,
        from_branch: &str,
        base_sha: &str,
    ) -> Result<EnsuredWorktree, CaptainError> {
        let lock = lock_for(&self.ensuring, task_id);
        let _held = lock.lock().await;
        if !is_trial_branch(from_branch) {
            return Err(validation(format!("{from_branch} is not a trial branch")));
        }
        self.require_owned(from_path)?;
        let rec = self.record_of(task_id)?;
        let repo = match &rec {
            Some(r) => r.repo.clone(),
            None => self.repo_for(Some(task_id)).await?,
        };
        let repo_p = Path::new(&repo);
        let path = self.path_for(task_id);
        let branch = branch_of(task_id);
        let from_exists = self.branch_exists(repo_p, from_branch).await;
        if !from_exists {
            if self.branch_exists(repo_p, &branch).await && self.is_worktree(Path::new(&path)).await
            {
                // Done before: git went through, the caller's bookkeeping did not.
                return self.record_adopted(task_id, &repo, &path, &branch, base_sha);
            }
            return Err(CaptainError::new(
                ErrorCode::Conflict,
                format!("branch {from_branch} is gone: its variant was cleaned up"),
            ));
        }
        // The task's own place must be empty of work: nothing committed past the trial's base and
        // nothing uncommitted.
        let own_live = rec
            .as_ref()
            .is_some_and(|r| r.removed_at.is_none() && r.path == path)
            && self.is_worktree(Path::new(&path)).await;
        if own_live {
            let dirty = self.dirty_files(Path::new(&path)).await?;
            if !dirty.is_empty() {
                return Err(CaptainError::new(
                    ErrorCode::Conflict,
                    format!(
                        "task {task_id}'s own worktree has uncommitted changes ({}); a pick would replace it",
                        dirty.len()
                    ),
                )
                .with_data(json!({ "dirtyFiles": dirty })));
            }
        }
        if self.branch_exists(repo_p, &branch).await {
            let ahead = self
                .g(
                    repo_p,
                    &[
                        "rev-list",
                        "--count",
                        &format!("{base_sha}..refs/heads/{branch}"),
                    ],
                )
                .await?;
            if ahead != "0" {
                return Err(CaptainError::new(
                    ErrorCode::Conflict,
                    format!(
                        "{branch} has {ahead} commit(s) of its own beyond the trial's base; a pick would replace them"
                    ),
                )
                .with_hint("pick again after moving that work elsewhere, or delete the branch"));
            }
        }
        if own_live {
            self.g(repo_p, &["worktree", "remove", &path]).await?;
            self.removed(Path::new(&path)).await;
        }
        if self.branch_exists(repo_p, &branch).await {
            self.g(repo_p, &["branch", "-D", &branch]).await?;
        }
        self.g(repo_p, &["worktree", "prune"]).await?;
        clear_stale_dir(Path::new(&path))?;
        mkdir_private(&self.d.worktrees_dir)?;
        if self.is_worktree(from_path).await {
            let from = from_path.to_string_lossy();
            self.g(repo_p, &["worktree", "move", &from, &path]).await?;
            self.removed(from_path).await;
        } else {
            self.g(repo_p, &["worktree", "add", "--quiet", &path, from_branch])
                .await?;
        }
        // Renaming a branch checked out in a worktree moves that worktree's HEAD with it.
        self.g(repo_p, &["branch", "-m", from_branch, &branch])
            .await?;
        // A moved worktree keeps its first admin name; one re-made here gets the path's own. Either
        // way it must be this directory's, or later pinned calls would use another's.
        let moved_as = from_path.file_name().unwrap_or_default();
        if check_registered(Path::new(&path), repo_p).is_err()
            && let Err(e) = check_registered_as(Path::new(&path), repo_p, moved_as)
        {
            return Err(CaptainError::new(ErrorCode::Conflict, e));
        }
        tracing::info!(task_id, from_branch, path, "trial variant adopted");
        self.record_adopted(task_id, &repo, &path, &branch, base_sha)
    }

    fn record_adopted(
        &self,
        task_id: &str,
        repo: &str,
        path: &str,
        branch: &str,
        base_sha: &str,
    ) -> Result<EnsuredWorktree, CaptainError> {
        let p = RecordWorktreeParams {
            task_id: task_id.to_owned(),
            repo: repo.to_owned(),
            path: path.to_owned(),
            branch: branch.to_owned(),
            base_sha: base_sha.to_owned(),
        };
        let rec = self
            .store()
            .command_as("system", |c, ctx| c.worktree_record(ctx, &p))?
            .worktree;
        Ok(EnsuredWorktree {
            path: rec.path,
            branch: rec.branch,
            base_sha: rec.base_sha,
            created: true,
        })
    }

    /// Re-pick (§21.3: the person may change a pick): the task's current work goes back to the
    /// variant branch it came from, so nothing is lost and the other variant can be adopted. The
    /// task's worktree must be clean; its directory is removed, the branch is kept.
    pub async fn release_to_variant(
        &self,
        task_id: &str,
        to_branch: &str,
    ) -> Result<(), CaptainError> {
        let lock = lock_for(&self.ensuring, task_id);
        let _held = lock.lock().await;
        if !is_trial_branch(to_branch) {
            return Err(validation(format!("{to_branch} is not a trial branch")));
        }
        let Some(rec) = self.record_of(task_id)? else {
            return Ok(());
        };
        let repo_p = Path::new(&rec.repo);
        let live = rec.removed_at.is_none() && self.is_worktree(Path::new(&rec.path)).await;
        if live {
            let dirty = self.dirty_files(Path::new(&rec.path)).await?;
            if !dirty.is_empty() {
                return Err(CaptainError::new(
                    ErrorCode::Conflict,
                    format!(
                        "task {task_id}'s worktree has uncommitted changes ({}); commit them before picking again",
                        dirty.len()
                    ),
                )
                .with_data(json!({ "dirtyFiles": dirty })));
            }
        }
        if self.branch_exists(repo_p, to_branch).await {
            return Err(CaptainError::new(
                ErrorCode::Conflict,
                format!("{to_branch} exists already; the earlier pick can't go back to it"),
            ));
        }
        if self.branch_exists(repo_p, &rec.branch).await {
            self.g(repo_p, &["branch", "-m", &rec.branch, to_branch])
                .await?;
        }
        if live {
            self.g(repo_p, &["worktree", "remove", &rec.path]).await?;
            self.removed(Path::new(&rec.path)).await;
        }
        self.store()
            .command_as("system", |c, ctx| c.worktree_removed(ctx, task_id))?;
        Ok(())
    }

    /// Worktree and branch items of a delete's cleanup job (§5.9 step 3); files are the runs
    /// domain's.
    pub async fn purge(&self, job: &CleanupJob) -> Vec<PurgeResult> {
        let mut out = Vec::new();
        for item in &job.items {
            if item.done {
                continue;
            }
            let r = match item.kind {
                CleanupItemKind::Worktree => self.remove(Path::new(&item.target), true).await,
                CleanupItemKind::Branch => self.delete_branch(&item.target).await,
                _ => continue,
            };
            out.push(PurgeResult {
                target: item.target.clone(),
                error: r.err().map(|e| e.body.message),
            });
        }
        out
    }

    /// Remove one orphaned worktree directory, after checking again that it still is one.
    pub async fn remove_orphan(&self, path: &Path) -> Result<bool, CaptainError> {
        if !self.orphans()?.iter().any(|p| Path::new(p) == path) {
            return Ok(false);
        }
        let repo = self.repo_of_worktree(path).await?;
        let p = path.to_string_lossy();
        // Registered with the repository: let git drop it; otherwise it is just a directory.
        if let Some(r) = &repo {
            self.raw(Path::new(r), &["worktree", "remove", "--force", &p])
                .await;
        }
        remove_all(path)?;
        if let Some(r) = &repo {
            self.raw(Path::new(r), &["worktree", "prune"]).await;
        }
        self.removed(path).await;
        Ok(true)
    }

    /// Directories under the worktrees directory no task accounts for (§5.9 step 4). Listed,
    /// never deleted: a wrong guess would destroy work.
    pub fn orphans(&self) -> Result<Vec<String>, CaptainError> {
        let Ok(rd) = std::fs::read_dir(&self.d.worktrees_dir) else {
            return Ok(Vec::new());
        };
        let mut names: Vec<String> = rd
            .filter_map(Result::ok)
            // Only real directories: a link would hand `git worktree remove --force` and the
            // removal below a path outside the worktrees directory.
            .filter(|e| std::fs::symlink_metadata(e.path()).is_ok_and(|m| m.is_dir()))
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        let mut known: HashSet<String> = self
            .store()
            .query(captain_core::Core::worktrees_all)?
            .into_iter()
            .filter(|w| w.removed_at.is_none())
            .map(|w| w.path)
            .collect();
        // A trial's variants (§21.2) live beside the tasks' worktrees until pick or delete.
        known.extend(
            self.store()
                .query(|c| {
                    c.trial_list(&captain_core::domains::trials::TrialListParams::default())
                })?
                .into_iter()
                .flat_map(|t| t.variants.into_iter().map(|v| v.worktree_path)),
        );
        Ok(names
            .into_iter()
            .filter(|n| !self.is_plain_dir_of(n))
            .map(|n| self.path_for(&n))
            .filter(|p| !known.contains(p))
            .collect())
    }

    /// `name` is a top-level task without a repository: the directory is its tree's (§15.2).
    fn is_plain_dir_of(&self, name: &str) -> bool {
        self.task(name)
            .is_ok_and(|t| t.id == name && t.parent_id.is_none() && t.no_repo)
    }

    // ---- model trials (§21.2) -----------------------------------------------------------------

    /// Where every variant of a trial on `task_id` starts: the task worktree's HEAD when it has one
    /// (its earlier commits are the task's work), else where its worktree would be cut. A task
    /// worktree with uncommitted files is refused: the variants would silently start without them.
    pub async fn trial_base(&self, task_id: &str) -> Result<(String, String), CaptainError> {
        if self.is_plain(task_id)? {
            return Err(validation(format!(
                "task {task_id}'s tree works in no repository: a trial compares git branches"
            )));
        }
        if let Some(rec) = self.live_record(task_id).await? {
            let dirty = self.dirty_files(Path::new(&rec.path)).await?;
            if !dirty.is_empty() {
                return Err(CaptainError::new(
                    ErrorCode::Conflict,
                    format!(
                        "task {task_id}'s worktree has uncommitted files ({}): commit or discard them first",
                        dirty.join(", ")
                    ),
                ));
            }
            let head = self.g(Path::new(&rec.path), &["rev-parse", "HEAD"]).await?;
            return Ok((rec.repo, head.trim().to_owned()));
        }
        let repo = self.repo_for(Some(task_id)).await?;
        let sha = self.cut_point(&repo, task_id).await?;
        Ok((repo, sha))
    }

    /// A variant's worktree on a new branch at `sha`. Not recorded as the task's worktree: only
    /// the picked variant becomes that.
    pub async fn add_trial_worktree(
        &self,
        repo: &str,
        path: &str,
        branch: &str,
        sha: &str,
    ) -> Result<(), CaptainError> {
        let repo_p = Path::new(repo);
        self.g(repo_p, &["worktree", "prune"]).await?;
        clear_stale_dir(Path::new(path))?;
        mkdir_private(&self.d.worktrees_dir)?;
        if self.branch_exists(repo_p, branch).await {
            return Err(CaptainError::new(
                ErrorCode::Conflict,
                format!("branch {branch} already exists (an earlier trial's variant)"),
            )
            .with_hint("pick or clean up the earlier trial first"));
        }
        self.g(
            repo_p,
            &["worktree", "add", "--quiet", "-b", branch, path, sha],
        )
        .await?;
        // As for a task's worktree: the admin directory must be this one's, not one an agent made
        // ahead of it.
        if let Err(e) = check_registered(Path::new(path), repo_p) {
            let _ = self
                .raw(repo_p, &["worktree", "remove", "--force", path])
                .await;
            let _ = self.raw(repo_p, &["branch", "-D", branch]).await;
            return Err(CaptainError::new(ErrorCode::Conflict, e));
        }
        Ok(())
    }

    /// Files changed, lines added and removed in `dir` since `base`, uncommitted work and new
    /// files included (what a verifier sees with `git diff <base>`).
    pub async fn diff_size(&self, dir: &Path, base: &str) -> (i64, i64, i64) {
        let mut files = 0;
        let mut ins = 0;
        let mut del = 0;
        let numstat = self.raw(dir, &["diff", "--numstat", base]).await;
        for line in numstat.stdout.lines() {
            let mut parts = line.split('\t');
            let (Some(a), Some(d)) = (parts.next(), parts.next()) else {
                continue;
            };
            files += 1;
            // Binary files show `-`.
            ins += a.parse::<i64>().unwrap_or(0);
            del += d.parse::<i64>().unwrap_or(0);
        }
        let untracked = self
            .raw(dir, &["ls-files", "--others", "--exclude-standard"])
            .await;
        for f in untracked.stdout.lines().filter(|l| !l.is_empty()) {
            files += 1;
            if let Ok(text) = std::fs::read_to_string(dir.join(f)) {
                ins += i64::try_from(text.lines().count()).unwrap_or(0);
            }
        }
        (files, ins, del)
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

fn refs(args: &[String]) -> Vec<&str> {
    args.iter().map(String::as_str).collect()
}

/// `-c` overrides that empty every filter driver named in `git config --name-only` output.
#[must_use]
pub fn filter_overrides(names: &str) -> Vec<String> {
    let mut drivers = std::collections::BTreeSet::new();
    for key in names.split('\n') {
        if let Some(rest) = key.trim().strip_prefix("filter.")
            && let Some((name, last)) = rest.rsplit_once('.')
            && !name.is_empty()
            && !last.is_empty()
        {
            drivers.insert(name.to_owned());
        }
    }
    drivers
        .into_iter()
        .flat_map(|n| {
            let mut out = Vec::new();
            for k in ["clean", "smudge", "process"] {
                out.push("-c".to_owned());
                out.push(format!("filter.{n}.{k}="));
            }
            out.push("-c".to_owned());
            out.push(format!("filter.{n}.required=false"));
            out
        })
        .collect()
}

/// A repository's directories from its top level (or, bare, its git directory), read from that
/// directory alone. A linked worktree's common directory is taken from where its git directory
/// sits, not from its `commondir` file, which sits in the common directory agents can write.
fn pin_repo(repo: &Path) -> Result<GitPin, String> {
    let dotgit = repo.join(".git");
    match std::fs::metadata(&dotgit) {
        Ok(m) if m.is_dir() => Ok(GitPin::At {
            git_dir: dotgit.clone(),
            work_tree: Some(repo.to_path_buf()),
            common_dir: dotgit,
        }),
        Ok(m) if m.is_file() => {
            let git_dir = repo.join(read_gitfile(&dotgit)?);
            let linked = git_dir
                .parent()
                .filter(|p| p.file_name().is_some_and(|n| n == "worktrees"))
                .and_then(Path::parent)
                .filter(|_| git_dir.join("commondir").is_file());
            let common_dir = linked.map_or_else(|| git_dir.clone(), Path::to_path_buf);
            Ok(GitPin::At {
                git_dir,
                work_tree: Some(repo.to_path_buf()),
                common_dir,
            })
        }
        _ if repo.join("HEAD").is_file() && repo.join("objects").is_dir() => Ok(GitPin::At {
            git_dir: repo.to_path_buf(),
            work_tree: None,
            common_dir: repo.to_path_buf(),
        }),
        _ => Err(format!("{} is not a git repository", repo.display())),
    }
}

/// A task worktree's directories: `<common>/worktrees/<its name>` of the recorded repository.
fn pin_worktree(repo: &Path, path: &Path) -> Result<GitPin, String> {
    let name = path
        .file_name()
        .ok_or_else(|| format!("{} has no name", path.display()))?;
    pin_worktree_as(repo, path, name)
}

/// As [`pin_worktree`], under an admin name other than the directory's own: a picked trial
/// variant's worktree keeps the name git gave it where it was made (`<task>-try-<k>`).
fn pin_worktree_as(repo: &Path, path: &Path, name: &std::ffi::OsStr) -> Result<GitPin, String> {
    let GitPin::At { common_dir, .. } = pin_repo(repo)? else {
        return Err(format!("{} is not a git repository", repo.display()));
    };
    let git_dir = common_dir.join("worktrees").join(name);
    // A link here would point git at an index and HEAD outside the repository.
    if !std::fs::symlink_metadata(&git_dir).is_ok_and(|m| m.is_dir()) {
        return Err(format!(
            "{} is not registered as a worktree of {}",
            path.display(),
            repo.display()
        ));
    }
    Ok(GitPin::At {
        git_dir,
        work_tree: Some(path.to_path_buf()),
        common_dir,
    })
}

/// `path` is registered in `repo` under its own name: the admin directory's `gitdir` names it.
fn check_registered(path: &Path, repo: &Path) -> Result<(), String> {
    let name = path
        .file_name()
        .ok_or_else(|| format!("{} has no name", path.display()))?;
    check_registered_as(path, repo, name)
}

fn check_registered_as(path: &Path, repo: &Path, name: &std::ffi::OsStr) -> Result<(), String> {
    let GitPin::At { git_dir, .. } = pin_worktree_as(repo, path, name)? else {
        return Err(format!("{} is not a git repository", repo.display()));
    };
    let back = std::fs::read_to_string(git_dir.join("gitdir")).map_err(|e| e.to_string())?;
    let back = git_dir.join(back.trim());
    if back.file_name().is_some_and(|n| n == ".git")
        && back.parent().is_some_and(|p| same_path(p, path))
    {
        Ok(())
    } else {
        Err(format!(
            "{} is registered in {} under another name",
            path.display(),
            repo.display()
        ))
    }
}

fn read_gitfile(file: &Path) -> Result<PathBuf, String> {
    let text = std::fs::read_to_string(file).map_err(|e| format!("{}: {e}", file.display()))?;
    text.trim()
        .strip_prefix("gitdir:")
        .map(|d| PathBuf::from(d.trim()))
        .ok_or_else(|| format!("{} is not a gitfile", file.display()))
}

/// An empty leftover directory is removed; anything else is the person's to look at.
fn clear_stale_dir(path: &Path) -> Result<(), CaptainError> {
    let Ok(mut rd) = std::fs::read_dir(path) else {
        return Ok(());
    };
    if rd.next().is_none() {
        std::fs::remove_dir(path)
            .map_err(|e| internal(format!("rmdir {}: {e}", path.display())))?;
        return Ok(());
    }
    Err(CaptainError::new(
        ErrorCode::Conflict,
        format!(
            "{} exists but is not a worktree of this repository",
            path.display()
        ),
    )
    .with_hint("move it away; Captain does not delete directories it cannot account for"))
}

fn remove_all(path: &Path) -> Result<(), CaptainError> {
    match std::fs::remove_dir_all(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(internal(format!("rm {}: {e}", path.display()))),
    }
}

fn is_sha(s: &str) -> bool {
    (40..=64).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && let Some(hex) = s.get(i + 1..i + 3)
            && let Ok(b) = u8::from_str_radix(hex, 16)
        {
            out.push(b);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The path of a porcelain v1 line, or `None` for a rename or a quoted (unusual) path.
fn status_path(line: &str) -> Option<&str> {
    let p = line.get(3..)?;
    (!p.contains(" -> ") && !p.starts_with('"')).then_some(p)
}

fn is_deletion(line: &str) -> bool {
    line.starts_with('D') || line.as_bytes().get(1) == Some(&b'D')
}

const HASH_BATCH: usize = 200;
/// A worktree with more dirty files than this compares the rest by status only.
const HASHED_PATHS_LIMIT: usize = 5_000;
const PLAIN_STATE_LIMIT: usize = 50_000;

/// Up to `limit` files under a directory, relative, sorted; empty when it is gone.
fn plain_files(dir: &Path, limit: usize) -> Vec<String> {
    let mut out = Vec::new();
    walk(dir, "", &mut |rel, _| {
        out.push(rel.to_owned());
        out.len() < limit
    });
    out.sort();
    out
}

/// Every file's path, size and mtime under a plain directory: changes when any file does.
fn plain_state(dir: &Path) -> String {
    let mut lines = Vec::new();
    walk(dir, "", &mut |rel, m| {
        let mtime = m
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_nanos());
        lines.push(format!("{rel}\t{}\t{mtime}", m.len()));
        lines.len() < PLAIN_STATE_LIMIT
    });
    lines.sort();
    lines.join("\n")
}

/// Depth-first over files (links are not followed); `visit` returns false to stop.
fn walk(dir: &Path, rel: &str, visit: &mut dyn FnMut(&str, &std::fs::Metadata) -> bool) -> bool {
    let Ok(rd) = std::fs::read_dir(dir.join(rel)) else {
        return true;
    };
    let mut entries: Vec<_> = rd.filter_map(Result::ok).collect();
    entries.sort_by_key(std::fs::DirEntry::file_name);
    for e in entries {
        let name = e.file_name().to_string_lossy().into_owned();
        let r = if rel.is_empty() {
            name
        } else {
            format!("{rel}/{name}")
        };
        let Ok(ft) = e.file_type() else { continue };
        if ft.is_dir() {
            if !walk(dir, &r, visit) {
                return false;
            }
            continue;
        }
        if let Ok(m) = std::fs::symlink_metadata(dir.join(&r))
            && !visit(&r, &m)
        {
            return false;
        }
    }
    true
}

#[cfg(test)]
#[allow(clippy::many_single_char_names)]
mod tests {
    use std::path::Path;

    use serde_json::json;

    use super::*;
    use crate::testkit::{commit_file, create, init_repo, runtime_at, set_intent, sh_git, store};

    struct Fx {
        tmp: tempfile::TempDir,
        store: Arc<Store>,
        wt: Arc<Worktrees>,
        problems: Arc<Mutex<Vec<MergeProblem>>>,
    }

    fn fx() -> Fx {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path().join("ws");
        init_repo(&ws);
        let rt = runtime_at(&dir.path().join("home"));
        let store = store(&rt);
        let wt = Worktrees::new(WorktreeDeps {
            store: Arc::clone(&store),
            workspace: ws.clone(),
            worktrees_dir: dir.path().join("home/worktrees"),
            git_env: None,
            on_removed: None,
            integration: None,
        });
        let problems = Arc::new(Mutex::new(Vec::new()));
        let p2 = Arc::clone(&problems);
        wt.set_on_merge_problem(Arc::new(move |p| p2.lock().unwrap().push(p.clone())));
        Fx {
            tmp: dir,
            store,
            wt,
            problems,
        }
    }

    #[tokio::test]
    async fn state_sees_an_append_to_a_dirty_file_beside_an_unhashable_path() {
        let f = fx();
        let t = create(&f.store, json!({"title": "t"}));
        let w = f.wt.ensure(&t.id).await.unwrap();
        let p = Path::new(&w.path);
        std::fs::write(p.join("README.md"), "hello\nwip\n").unwrap();
        // git hash-object refuses a link to a directory.
        std::os::unix::fs::symlink(std::env::temp_dir(), p.join("leak")).unwrap();
        let before = f.wt.state(p).await;
        std::fs::write(p.join("README.md"), "hello\nwip\nverifier\n").unwrap();
        assert_ne!(f.wt.state(p).await, before);
    }

    #[tokio::test]
    async fn ensure_creates_once_and_records() {
        let f = fx();
        let root = create(&f.store, json!({"title": "root"}));
        let a = f.wt.ensure(&root.id).await.unwrap();
        assert!(a.created);
        assert_eq!(a.branch, format!("captain/{}", root.id));
        assert!(Path::new(&a.path).join("README.md").exists());
        let b = f.wt.ensure(&root.id).await.unwrap();
        assert!(!b.created);
        assert_eq!(a.path, b.path);
        let rec = f
            .store
            .query(|c| c.worktree_for_task(&root.id))
            .unwrap()
            .unwrap();
        assert_eq!(rec.base_sha, a.base_sha);
        // Two at once: one `worktree add`.
        let child = create(&f.store, json!({"title": "c", "parentId": root.id}));
        let (x, y) = tokio::join!(f.wt.ensure(&child.id), f.wt.ensure(&child.id));
        assert_ne!(x.unwrap().created, y.unwrap().created);
    }

    #[tokio::test]
    async fn subtask_starts_with_finished_siblings_merged() {
        let f = fx();
        let root = create(&f.store, json!({"title": "root"}));
        let a = create(&f.store, json!({"title": "a", "parentId": root.id}));
        let wa = f.wt.ensure(&a.id).await.unwrap();
        commit_file(Path::new(&wa.path), "a.txt", "a\n");
        assert_eq!(f.wt.scan_commits(&a.id, None).await.unwrap(), 1);
        set_intent(&f.store, &a.id, TaskIntent::Done);
        let b = create(&f.store, json!({"title": "b", "parentId": root.id}));
        let wb = f.wt.ensure(&b.id).await.unwrap();
        assert!(
            Path::new(&wb.path).join("a.txt").exists(),
            "b starts with a's work"
        );
        let rec = f
            .store
            .query(|c| c.worktree_for_task(&a.id))
            .unwrap()
            .unwrap();
        assert!(rec.merged_sha.is_some());
    }

    #[tokio::test]
    async fn conflict_is_aborted_and_reported_once() {
        let f = fx();
        let root = create(&f.store, json!({"title": "root"}));
        let wr = f.wt.ensure(&root.id).await.unwrap();
        let a = create(&f.store, json!({"title": "a", "parentId": root.id}));
        let wa = f.wt.ensure(&a.id).await.unwrap();
        commit_file(Path::new(&wa.path), "README.md", "from a\n");
        commit_file(Path::new(&wr.path), "README.md", "from root\n");
        set_intent(&f.store, &a.id, TaskIntent::Done);
        let p = f.wt.integrate(&root.id).await.unwrap();
        assert_eq!(p.len(), 1);
        assert_eq!(p[0].conflicts, ["README.md"]);
        assert_eq!(
            f.wt.state(Path::new(&wr.path)).await.lines().count(),
            1,
            "merge aborted"
        );
        f.wt.integrate(&root.id).await.unwrap();
        assert_eq!(
            f.problems.lock().unwrap().len(),
            1,
            "same heads: reported once"
        );
    }

    #[tokio::test]
    async fn direct_mode_cuts_from_default_branch() {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path().join("ws");
        init_repo(&ws);
        let rt = runtime_at(&dir.path().join("home"));
        let store = store(&rt);
        let wt = Worktrees::new(WorktreeDeps {
            store: Arc::clone(&store),
            workspace: ws.clone(),
            worktrees_dir: dir.path().join("home/worktrees"),
            git_env: None,
            on_removed: None,
            integration: Some(Arc::new(|| IntegrationMode::Direct)),
        });
        let root = create(&store, json!({"title": "root"}));
        let wr = wt.ensure(&root.id).await.unwrap();
        commit_file(Path::new(&wr.path), "r.txt", "r\n");
        let c = create(&store, json!({"title": "c", "parentId": root.id}));
        let wc = wt.ensure(&c.id).await.unwrap();
        assert!(!Path::new(&wc.path).join("r.txt").exists());
        assert_eq!(wc.base_sha, sh_git(&ws, &["rev-parse", "main"]));
    }

    #[tokio::test]
    async fn restore_undoes_only_what_was_clean() {
        let f = fx();
        let root = create(&f.store, json!({"title": "root"}));
        let w = f.wt.ensure(&root.id).await.unwrap();
        let p = Path::new(&w.path);
        std::fs::write(p.join("wip.txt"), "worker's\n").unwrap();
        let place = f.wt.place(&root.id).await.unwrap();
        let before = f.wt.state_of(&place).await;
        std::fs::write(p.join("README.md"), "verifier wrote\n").unwrap();
        std::fs::write(p.join("junk.txt"), "x").unwrap();
        assert!(f.wt.restore(&place, &before).await);
        assert_eq!(
            std::fs::read_to_string(p.join("README.md")).unwrap(),
            "hello\n"
        );
        assert!(p.join("wip.txt").exists() && !p.join("junk.txt").exists());
        // #177: an already-dirty file edited again is noticed and left alone.
        let before = f.wt.state_of(&place).await;
        std::fs::write(p.join("wip.txt"), "worker's\nmore\n").unwrap();
        assert_ne!(f.wt.state_of(&place).await, before);
        assert!(!f.wt.restore(&place, &before).await);
    }

    #[tokio::test]
    async fn inspect_dirty_merged_and_orphans() {
        let f = fx();
        let root = create(&f.store, json!({"title": "root"}));
        let w = f.wt.ensure(&root.id).await.unwrap();
        std::fs::write(Path::new(&w.path).join("x.txt"), "x").unwrap();
        let s = f.wt.inspect(&root.id).await.unwrap();
        assert_eq!(s.live.len(), 1);
        assert_eq!(s.dirty[0].files, ["x.txt"]);
        assert_eq!(
            s.merged,
            std::slice::from_ref(&w.branch),
            "no commits yet: main contains it"
        );
        let e = Worktrees::refuse_dirty(&s, false).unwrap_err();
        assert_eq!(e.code(), ErrorCode::Forbidden);
        assert!(Worktrees::refuse_dirty(&s, true).is_ok());
        assert_eq!(f.wt.remove_subtree(&s, true).await.unwrap(), 1);
        assert!(!Path::new(&w.path).exists());
        // A stray directory is an orphan; a no-repo tree's dir is not.
        let stray = f.wt.path_for("t_stray");
        std::fs::create_dir_all(&stray).unwrap();
        let plain = create(&f.store, json!({"title": "notes", "noRepo": true}));
        let place = f.wt.place(&plain.id).await.unwrap();
        assert!(matches!(place, TaskPlace::Plain { .. }));
        assert_eq!(f.wt.orphans().unwrap(), std::slice::from_ref(&stray));
        assert!(f.wt.remove_orphan(Path::new(&stray)).await.unwrap());
        assert!(f.wt.orphans().unwrap().is_empty());
        assert!(f.wt.ensure(&plain.id).await.is_err());
    }

    #[tokio::test]
    async fn require_repo_names_the_fix() {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path().join("ws");
        init_repo(&ws.join("app"));
        let rt = runtime_at(&dir.path().join("home"));
        let store = store(&rt);
        let wt = Worktrees::new(WorktreeDeps {
            store: Arc::clone(&store),
            workspace: ws.clone(),
            worktrees_dir: dir.path().join("home/worktrees"),
            git_env: None,
            on_removed: None,
            integration: None,
        });
        let r = wt.repos().await;
        assert!(!r.workspace_is_repo);
        assert_eq!(r.repos, ["app"]);
        let e = wt
            .require_repo(RepoOf::New {
                title: "x",
                repo: None,
                no_repo: false,
            })
            .await
            .unwrap_err();
        assert!(
            e.body
                .message
                .starts_with("\"x\" has no repository to run in")
        );
        assert!(e.body.hint.unwrap().contains("--repo"));
        wt.require_repo(RepoOf::New {
            title: "x",
            repo: Some("app"),
            no_repo: false,
        })
        .await
        .unwrap();
        let t = create(&store, json!({"title": "y", "phase": "draft"}));
        let e = wt.require_repo(RepoOf::Task(&t.id)).await.unwrap_err();
        assert!(
            e.body
                .hint
                .unwrap()
                .contains(&format!("capi task set {}", t.id))
        );
    }

    /// A finished trial of `n` variants as trials make them: worktrees `<task>-try-<k>` cut at
    /// `base`, with their rows, so pinned git runs in them.
    fn trial(f: &Fx, task: &str, base: &str, n: i64) -> (String, Vec<(String, String)>) {
        use captain_core::domains::trials::{
            CreateTrialParams, NewTrialVariant, VariantEndParams, VariantRunParams,
        };
        let mut out = Vec::new();
        for k in 1..=n {
            let path = format!("{}-try-{k}", f.wt.path_for(task));
            let branch = format!("captain/{task}-try-{k}");
            sh_git(
                f.wt.workspace(),
                &["worktree", "add", "-q", "-b", &branch, &path, base],
            );
            out.push((path, branch));
        }
        let p = CreateTrialParams {
            task_id: task.to_owned(),
            brief_snapshot: "b".into(),
            brief_hash: "h".into(),
            base_sha: base.to_owned(),
            budget_usd: 1.0,
            verifier_model: "haiku".into(),
            variants: out
                .iter()
                .map(|(path, branch)| NewTrialVariant {
                    model: "haiku".into(),
                    effort: None,
                    branch: branch.clone(),
                    worktree_path: path.clone(),
                })
                .collect(),
            id: None,
        };
        let id = f
            .store
            .command_as("user", |c, ctx| c.trial_create(ctx, &p))
            .unwrap()
            .trial
            .trial
            .id;
        let elsewhere = create(&f.store, json!({"title": "runs"}));
        for k in 1..=n {
            let run = crate::testkit::live_run(
                &f.store,
                Some(&elsewhere.id),
                captain_core::RunRole::Worker,
            );
            let rp = VariantRunParams {
                trial_id: id.clone(),
                variant: k,
                run_id: run.id,
            };
            f.store
                .command_as("system", |c, ctx| c.trial_variant_set_run(ctx, &rp))
                .unwrap();
            let ep = VariantEndParams {
                trial_id: id.clone(),
                variant: k,
                outcome: Some(captain_core::TrialOutcome::Finished),
                ..VariantEndParams::default()
            };
            f.store
                .command_as("system", |c, ctx| c.trial_variant_end(ctx, &ep))
                .unwrap();
        }
        (id, out)
    }

    fn picked(f: &Fx, trial_id: &str, k: i64) {
        let p = captain_core::domains::trials::PickParams {
            trial_id: trial_id.to_owned(),
            variant: k,
            reason: "test".into(),
        };
        f.store
            .command_as("user", |c, ctx| c.trial_pick(ctx, &p))
            .unwrap();
    }

    #[tokio::test]
    async fn picked_variant_becomes_the_tasks_worktree_and_a_repick_gives_it_back() {
        let f = fx();
        let t = create(&f.store, json!({"title": "t"}));
        let base = sh_git(f.wt.workspace(), &["rev-parse", "HEAD"]);
        let (id, v) = trial(&f, &t.id, &base, 2);
        let ((p1, b1), (p2, b2)) = (v[0].clone(), v[1].clone());
        commit_file(Path::new(&p1), "one.txt", "1\n");
        commit_file(Path::new(&p2), "two.txt", "2\n");
        std::fs::write(Path::new(&p1).join("wip.txt"), "uncommitted\n").unwrap();

        let w =
            f.wt.adopt_variant(&t.id, Path::new(&p1), &b1, &base)
                .await
                .unwrap();
        picked(&f, &id, 1);
        assert_eq!(w.path, f.wt.path_for(&t.id));
        assert_eq!(w.branch, format!("captain/{}", t.id));
        let here = Path::new(&w.path);
        assert!(here.join("one.txt").exists());
        assert!(
            here.join("wip.txt").exists(),
            "uncommitted work moves along"
        );
        assert!(!Path::new(&p1).exists());
        assert!(!f.wt.branch_exists(f.wt.workspace(), &b1).await);
        assert_eq!(sh_git(here, &["branch", "--show-current"]), w.branch);
        // Again: nothing to do.
        f.wt.adopt_variant(&t.id, Path::new(&p1), &b1, &base)
            .await
            .unwrap();

        // Dirty: a re-pick would throw the work away.
        let e = f.wt.release_to_variant(&t.id, &b1).await.unwrap_err();
        assert_eq!(e.body.code, ErrorCode::Conflict);
        sh_git(here, &["add", "."]);
        sh_git(here, &["commit", "-q", "-m", "wip"]);
        // The other variant's worktree was cleaned up at the first pick; its branch is kept.
        sh_git(f.wt.workspace(), &["worktree", "remove", "--force", &p2]);
        f.wt.release_to_variant(&t.id, &b1).await.unwrap();
        assert!(f.wt.branch_exists(f.wt.workspace(), &b1).await);
        let w =
            f.wt.adopt_variant(&t.id, Path::new(&p2), &b2, &base)
                .await
                .unwrap();
        picked(&f, &id, 2);
        let here = Path::new(&w.path);
        assert!(here.join("two.txt").exists());
        assert!(!here.join("one.txt").exists());
        let rec = f
            .store
            .query(|c| c.worktree_for_task(&t.id))
            .unwrap()
            .unwrap();
        assert!(rec.removed_at.is_none());
        assert_eq!(rec.path, w.path);
    }

    #[tokio::test]
    async fn pick_never_replaces_the_tasks_own_work() {
        let f = fx();
        let t = create(&f.store, json!({"title": "t"}));
        let own = f.wt.ensure(&t.id).await.unwrap();
        let (_, v) = trial(&f, &t.id, &own.base_sha, 1);
        let (p1, b1) = v[0].clone();
        commit_file(Path::new(&own.path), "mine.txt", "m\n");
        let e =
            f.wt.adopt_variant(&t.id, Path::new(&p1), &b1, &own.base_sha)
                .await
                .unwrap_err();
        assert_eq!(e.body.code, ErrorCode::Conflict);
        assert!(e.body.message.contains("commit(s) of its own"));
        assert!(Path::new(&p1).exists());
        // A worktree with nothing of its own is replaced.
        let t2 = create(&f.store, json!({"title": "t2"}));
        let own2 = f.wt.ensure(&t2.id).await.unwrap();
        let (_, v) = trial(&f, &t2.id, &own2.base_sha, 1);
        let (p2, b2) = v[0].clone();
        commit_file(Path::new(&p2), "v.txt", "v\n");
        let w =
            f.wt.adopt_variant(&t2.id, Path::new(&p2), &b2, &own2.base_sha)
                .await
                .unwrap();
        assert!(Path::new(&w.path).join("v.txt").exists());
        let e =
            f.wt.adopt_variant(&t2.id, Path::new(&p2), "captain/x", &own2.base_sha)
                .await
                .unwrap_err();
        assert_eq!(e.body.code, ErrorCode::Validation);
    }

    #[test]
    fn trial_branches() {
        assert!(is_trial_branch("captain/t_01abc-try-1"));
        assert!(is_trial_branch("refs/heads/captain/t_01abc-try-12"));
        assert!(!is_trial_branch("captain/t_01abc"));
        assert!(!is_trial_branch("captain/t_01abc-try-"));
        assert!(!is_trial_branch("captain/t_01abc-try-x"));
        assert!(!is_trial_branch("feature/t-try-1"));
    }

    #[test]
    fn helpers() {
        assert_eq!(percent_decode("/a%20b"), "/a b");
        assert_eq!(branch_target(Some("/r"), "captain/t_1"), "/r::captain/t_1");
        assert!(is_sha(&"a".repeat(40)));
        assert!(!is_sha("abc"));
        assert_eq!(status_path("R  a -> b"), None);
        assert_eq!(status_path("?? x y"), Some("x y"));
    }

    /// A git directory an agent could make: a copy of the real one whose config signs commits
    /// and smudges every file with scripts that leave `marker`.
    fn evil_gitdir(common: &Path, at: &Path, marker: &Path) {
        let ok = std::process::Command::new("cp")
            .arg("-R")
            .arg(common)
            .arg(at)
            .status()
            .unwrap()
            .success();
        assert!(ok);
        let script = at.with_extension("sh");
        std::fs::write(
            &script,
            format!("#!/bin/sh\ntouch {}\ncat\n", marker.display()),
        )
        .unwrap();
        std::fs::set_permissions(&script, std::os::unix::fs::PermissionsExt::from_mode(0o755))
            .unwrap();
        let cfg = at.join("config");
        let cfg = cfg.to_str().unwrap();
        let s = script.to_str().unwrap();
        for (k, v) in [
            ("commit.gpgsign", "true"),
            ("gpg.format", "openpgp"),
            ("gpg.program", s),
            ("filter.evil.smudge", s),
            ("filter.evil.clean", s),
            ("core.editor", s),
        ] {
            sh_git(at, &["config", "--file", cfg, k, v]);
        }
        std::fs::create_dir_all(at.join("info")).unwrap();
        std::fs::write(at.join("info/attributes"), "* filter=evil\n").unwrap();
    }

    /// Plain git in `dir`, as an agent or a careless caller would run it, leaves `marker`: the
    /// redirection is real, so a test that sees no marker from the daemon means something.
    fn redirection_works(dir: &Path, marker: &Path) {
        let mut cmd = std::process::Command::new("git");
        for (k, _) in std::env::vars_os() {
            if k.to_string_lossy().starts_with("GIT_") {
                cmd.env_remove(k);
            }
        }
        let _ = cmd
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "commit-tree",
                "-S",
                "-m",
                "probe",
                "HEAD^{tree}",
            ])
            .current_dir(dir)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .unwrap();
        assert!(marker.exists(), "unpinned git did not use the fake gitdir");
        std::fs::remove_file(marker).unwrap();
    }

    /// A finished subtask on `root`'s branch, ready to be merged; returns the parent worktree.
    async fn ready_to_merge(f: &Fx) -> (Task, Task, EnsuredWorktree) {
        let root = create(&f.store, json!({"title": "root"}));
        let wr = f.wt.ensure(&root.id).await.unwrap();
        let a = create(&f.store, json!({"title": "a", "parentId": root.id}));
        let wa = f.wt.ensure(&a.id).await.unwrap();
        commit_file(Path::new(&wa.path), "a.txt", "a\n");
        set_intent(&f.store, &a.id, TaskIntent::Done);
        (root, a, wr)
    }

    async fn assert_merged_without(f: &Fx, root: &Task, a: &Task, marker: &Path) {
        let problems = f.wt.integrate(&root.id).await.unwrap();
        assert!(problems.is_empty(), "{problems:?}");
        let rec = f
            .store
            .query(|c| c.worktree_for_task(&a.id))
            .unwrap()
            .unwrap();
        assert!(rec.merged_sha.is_some(), "the subtask was merged");
        assert!(!marker.exists(), "the fake gitdir's config ran");
    }

    #[tokio::test]
    async fn a_redirected_gitfile_is_never_read() {
        let f = fx();
        let (root, a, wr) = ready_to_merge(&f).await;
        let common = f.wt.workspace().join(".git");
        let evil = f.tmp.path().join("evil");
        let marker = f.tmp.path().join("pwned");
        evil_gitdir(&common, &evil, &marker);
        let wt = Path::new(&wr.path);
        std::fs::write(wt.join(".git"), format!("gitdir: {}\n", evil.display())).unwrap();
        redirection_works(wt, &marker);
        // The next run's sandbox gets the real common directory, not the agent's choice.
        let got = f.wt.common_dir(wt).await.unwrap();
        assert!(same_path(Path::new(&got), &common), "{got}");
        assert!(f.wt.is_worktree(wt).await);
        f.wt.state(wt).await;
        assert_merged_without(&f, &root, &a, &marker).await;
    }

    #[tokio::test]
    async fn a_redirected_commondir_is_never_read() {
        let f = fx();
        let (root, a, wr) = ready_to_merge(&f).await;
        let common = f.wt.workspace().join(".git");
        let evil = f.tmp.path().join("evil");
        let marker = f.tmp.path().join("pwned");
        evil_gitdir(&common, &evil, &marker);
        let wt = Path::new(&wr.path);
        let admin = common.join("worktrees").join(&root.id);
        std::fs::write(admin.join("commondir"), format!("{}\n", evil.display())).unwrap();
        redirection_works(wt, &marker);
        // The main repository's own git directory takes a commondir file too.
        std::fs::write(common.join("commondir"), format!("{}\n", evil.display())).unwrap();
        redirection_works(f.wt.workspace(), &marker);
        assert_merged_without(&f, &root, &a, &marker).await;
        // A new worktree checks files out from the repository's own config.
        let b = create(&f.store, json!({"title": "b"}));
        f.wt.ensure(&b.id).await.unwrap();
        assert!(!marker.exists(), "the fake gitdir's smudge filter ran");
        std::fs::remove_file(common.join("commondir")).unwrap();
    }

    #[tokio::test]
    async fn a_taken_admin_name_is_refused() {
        let f = fx();
        let t = create(&f.store, json!({"title": "t"}));
        // An agent made the directory git would register the next worktree under.
        let admin = f.wt.workspace().join(".git/worktrees").join(&t.id);
        std::fs::create_dir_all(&admin).unwrap();
        // Pointing at a file that exists, so `worktree prune` keeps it.
        let readme = f.wt.workspace().join("README.md");
        std::fs::write(admin.join("gitdir"), format!("{}\n", readme.display())).unwrap();
        let err = f.wt.ensure(&t.id).await.unwrap_err();
        assert_eq!(err.code(), ErrorCode::Conflict, "{err:?}");
        assert!(!Path::new(&f.wt.path_for(&t.id)).exists());
    }

    #[tokio::test]
    async fn git_refuses_a_task_directory_without_a_row() {
        let f = fx();
        let stray = f.wt.path_for("stray");
        std::fs::create_dir_all(&stray).unwrap();
        let r = f.wt.raw(Path::new(&stray), &["status"]).await;
        assert_eq!(r.code, crate::domains::git::cmd::REFUSED);
    }

    #[tokio::test]
    async fn orphans_skip_links() {
        let f = fx();
        let t = create(&f.store, json!({"title": "t"}));
        f.wt.ensure(&t.id).await.unwrap();
        let outside = f.tmp.path().join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("keep"), "x").unwrap();
        let link = f.wt.path_for("link");
        std::os::unix::fs::symlink(&outside, &link).unwrap();
        std::fs::write(f.wt.path_for("file"), "x").unwrap();
        assert!(f.wt.orphans().unwrap().is_empty());
        assert!(!f.wt.remove_orphan(Path::new(&link)).await.unwrap());
        assert!(outside.join("keep").exists());
    }
}
