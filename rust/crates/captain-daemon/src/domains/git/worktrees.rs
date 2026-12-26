//! One git worktree per task (issue #58, §19.3): `<worktreesDir>/<task>` on a branch named after it
//! (`naming.rs`).
//! A top-level task's branch is cut from the default branch and is its tree's integration branch; a
//! subtask's is cut from its parent's, after every finished sibling has been merged into it, so a
//! task that waits on another starts with that work (Mac mini 12/16: without it, workers
//! cherry-picked from each other and no branch held the whole result). A run's cwd is its worktree.
//!
//! A tree without a repository (§15.2) runs in one plain directory in `<workspace>/Artifacts`
//! (`artifacts`, #252). Trees from before keep `<worktreesDir>/<root>`, treated like a worktree.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use captain_core::{RecordWorktreeParams, Task, TaskIntent, TaskTreeParams, WorktreeRecord};
use captain_protocol::{CaptainError, ErrorCode};
use serde::Serialize;

use super::checkout_state::is_half_way;
use super::cmd::{GitOptions, GitPin, git, git_ok};
use crate::domain::BoxFuture;
use crate::domains::proc::Output;
use crate::store::Store;
use pin::{check_registered, pin_repo, pin_worktree, pin_worktree_as};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum IntegrationMode {
    /// Subtasks are cut from their parent's branch and merged back into it (§19.3).
    #[default]
    Tree,
    /// Each subtask gets its own PR against the default branch (`worktrees/direct.rs`).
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
#[serde(rename_all = "camelCase")]
pub struct DirtyDir {
    pub task_id: String,
    /// For the person: an archived task's title is not in a client's store.
    pub title: String,
    pub path: String,
    pub files: Vec<String>,
    /// Some of it is commits of a submodule that are nowhere else: no commit here can hold them.
    #[serde(skip)]
    pub unpushed: bool,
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
    /// Archived tasks' uncommitted work, kept by the archive; and the (repository, task) of each.
    pub saved: Vec<DirtyDir>,
    pub saved_refs: Vec<(String, String)>,
    /// Archived tasks with ignored files kept (`ignored.rs`).
    pub ignored: Vec<String>,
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

/// A trial variant's branch (§21.2): `quoll/<task>-try-<k>`, beside the task's own branch rather
/// than under it, since git cannot hold `quoll/<task>` and `quoll/<task>/try-1` at once.
#[must_use]
pub fn is_trial_branch(name: &str) -> bool {
    let name = name.strip_prefix("refs/heads/").unwrap_or(name);
    naming::after_prefix(name)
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
    /// `tree` unless config.json says `git.integration: "direct"`; a tree takes it when it starts.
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

pub(in crate::domains::git) type Locks = Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>;

pub struct Worktrees {
    d: WorktreeDeps,
    /// One ensure per task at a time: two runs started together must not both `worktree add`.
    ensuring: Locks,
    /// Tasks whose trial is being got ready.
    trying: Locks,
    /// Merges into one parent branch run one at a time.
    merging: Locks,
    /// `git worktree` commands on one repository run one at a time: git reads every worktree's
    /// admin directory, and one that another `worktree add` is still writing fails it (`failed to
    /// read …/worktrees/<other>/commondir`) when two tasks start together.
    admin: Locks,
    /// Told about a finished subtask that could not be merged (an ask, set at startup).
    on_merge_problem: OnceLock<OnMergeProblem>,
    reported: Mutex<HashSet<String>>,
    /// How a new worktree is prepared (config.json `setup`), set at startup.
    setup: OnceLock<SetupOf>,
    /// Commits that only brought the default branch into a PR's branch.
    brought_in: brought_in::BroughtIn,
    tidied: tokio::sync::Mutex<build_output::Tidied>,
}

impl std::fmt::Debug for Worktrees {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Worktrees")
            .field("workspace", &self.d.workspace)
            .field("worktrees_dir", &self.d.worktrees_dir)
            .finish_non_exhaustive()
    }
}

pub(in crate::domains::git) fn lock_for(locks: &Locks, key: &str) -> Arc<tokio::sync::Mutex<()>> {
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
            brought_in: brought_in::record(&deps.worktrees_dir),
            d: deps,
            ensuring: Mutex::default(),
            trying: Mutex::default(),
            merging: Mutex::default(),
            admin: Mutex::default(),
            on_merge_problem: OnceLock::new(),
            reported: Mutex::default(),
            setup: OnceLock::new(),
            tidied: tokio::sync::Mutex::default(),
        })
    }

    /// Set once at startup.
    pub fn set_setup(&self, f: SetupOf) {
        let _ = self.setup.set(f);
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
        let pin = self.pin_for(cwd);
        GitOptions {
            env: self.d.git_env.clone(),
            network: matches!(&pin, Some(GitPin::At { common_dir, .. })
                if lazy::downloads_as_needed(common_dir)),
            pin,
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
            return pin_worktree(repo, path).or_else(|e| {
                // A trial variant moved here by a pick: git still knows it by its first name.
                match self.moved_variant_name(&task_id, repo, path) {
                    Some(name) => pin_worktree_as(repo, path, &name),
                    None => Err(e),
                }
            });
        }
        // A trial variant's worktree (§21.2): recorded on its trial, not as a task's.
        if let Some(repo) = self.trial_variant_repo(&task_id, path) {
            return pin_worktree(Path::new(&repo), path);
        }
        // Left behind (its row went with a restored backup): of a repository Captain has on record,
        // when that repository itself names the directory.
        let all = self.store().query(captain_core::Core::worktrees_all);
        let known: std::collections::BTreeSet<String> = all
            .map_err(|e| e.body.message)?
            .into_iter()
            .map(|w| w.repo)
            .collect();
        known
            .iter()
            .map(Path::new)
            .find(|r| check_registered(path, r).is_ok())
            .map_or_else(
                || Err("no task worktree is recorded there".to_owned()),
                |r| pin_worktree(r, path),
            )
    }

    async fn g(&self, cwd: &Path, args: &[&str]) -> Result<String, CaptainError> {
        let _held = self.admin_turn(cwd, args).await;
        Ok(Box::pin(git_ok(cwd, args, &self.git_options(cwd))).await?)
    }

    async fn raw(&self, cwd: &Path, args: &[&str]) -> Output {
        let _held = self.admin_turn(cwd, args).await;
        Box::pin(git(cwd, args, &self.git_options(cwd))).await
    }

    /// Held for one `git worktree …` command; other commands need none. Held only while one git
    /// process runs, so it can never be held across another lock's wait.
    async fn admin_turn(
        &self,
        cwd: &Path,
        args: &[&str],
    ) -> Option<tokio::sync::OwnedMutexGuard<()>> {
        if args.first() != Some(&"worktree") {
            return None;
        }
        let key = std::fs::canonicalize(cwd).unwrap_or_else(|_| cwd.to_path_buf());
        let lock = lock_for(&self.admin, &key.to_string_lossy());
        Some(lock.lock_owned().await)
    }

    fn store(&self) -> &Store {
        &self.d.store
    }

    fn task(&self, id: &str) -> Result<Task, CaptainError> {
        self.store().query(|c| c.task_row(id))
    }

    pub(super) fn record_of(&self, task_id: &str) -> Result<Option<WorktreeRecord>, CaptainError> {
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
        let remote = self.remote_name(cwd).await;
        let r = self
            .raw(cwd, &["remote", "get-url", "--push", &remote])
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
            return Ok(vec![self.plain_dir(&root)]);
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
        let path = self.plain_dir(&root);
        // The person's own folder, readable like the rest of their workspace.
        std::fs::create_dir_all(&path).map_err(|e| internal(format!("mkdir {path}: {e}")))?;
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
        if let Some(r) = &rec
            && r.removed_at.is_none()
            && !self.unfinished(Path::new(&r.path))
            && gone::still_there(Path::new(&r.repo), Path::new(&r.path))?
            && self.stands(Path::new(&r.path)).await?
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
        let path_p = Path::new(&path);
        let branch = self.branch_for(task_id, repo_p).await?;
        moved::check(rec.as_ref(), path_p)?;
        self.make_room(repo_p, path_p).await?;
        let base_sha = if self.branch_exists(repo_p, &branch).await {
            // Unarchived (or the row was lost): the branch holds the task's work.
            let sha = match &rec {
                Some(r) => r.base_sha.clone(),
                None => {
                    self.g(repo_p, &["rev-parse", &format!("refs/heads/{branch}")])
                        .await?
                }
            };
            self.add_worktree(repo_p, path_p, &[&path, &branch]).await?;
            sha
        } else {
            self.settle_direct(task_id)?;
            let sha = self.cut_point(&repo, task_id).await?;
            self.add_worktree(repo_p, path_p, &["-b", &branch, &path, &sha])
                .await?;
            sha
        };
        // git names the admin directory after the path, with a number added when the name is
        // taken (an agent can make `<common>/worktrees/<future task>`): every later call pins
        // the plain name, so it must be this worktree's.
        if let Err(e) = check_registered(path_p, repo_p) {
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
        self.bring_back(task_id, path_p, repo_p).await?;
        self.prepare(task_id, Path::new(&path), repo_p, &base_sha)
            .await;
        tracing::info!(task_id, path, branch, base_sha, "worktree ready");
        Ok(EnsuredWorktree {
            path,
            branch,
            base_sha,
            created: true,
        })
    }

    fn mode(&self) -> IntegrationMode {
        self.d
            .integration
            .as_ref()
            .map_or(IntegrationMode::Tree, |f| f())
    }

    /// Where a new task branch starts: its parent's branch with finished siblings merged in, or
    /// where its own PR starts (`pr_units.rs`).
    async fn cut_point(&self, repo: &str, task_id: &str) -> Result<String, CaptainError> {
        let task = self.task(task_id)?;
        if let Some(cut) = self.unit_cut(Path::new(repo), &task).await? {
            return Ok(cut);
        }
        let Some(parent_id) = task.parent_id.clone() else {
            return self.fresh_default_sha(Path::new(repo)).await;
        };
        let parent = self.ensure(&parent_id).await?;
        // The agent there, or the person, solves a merge: this one starts from what is committed, and
        // `work_not_here` names what it lacks. Refused, it was not started when that merge was done
        // either (exploratory TQ109, 12/25).
        let brought = async {
            self.integrate(&parent_id).await?;
            self.bring_waited(Path::new(repo), &task, &parent_id, Path::new(&parent.path))
                .await
        };
        match brought.await {
            Err(e) if is_half_way(&e.body.message) => {
                tracing::info!(task_id, parent_id, "starts beside an unfinished merge");
            }
            other => other?,
        }
        self.g(
            Path::new(repo),
            &["rev-parse", &format!("refs/heads/{}", parent.branch)],
        )
        .await
    }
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
    if gone::remove_hollow(path)? {
        return Ok(());
    }
    Err(CaptainError::new(
        ErrorCode::Conflict,
        format!(
            "{} exists but is not a worktree of this repository",
            path.display()
        ),
    )
    .with_hint("move it away; Quoll does not delete directories it cannot account for"))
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

mod across_parts;
mod artifacts;
mod aside;
mod brought_in;
mod build_output;
mod checked;
pub use checked::Since;
mod cleanup;
mod closed;
mod direct;
mod exclude;
mod first_commit;
mod forget;
mod gone;
mod half_merged;
mod hand_on;
pub use hand_on::{Handed, SoFar};
mod ignored;
mod language;
mod lazy;
mod left_out;
mod made_here;
mod making;
mod merge;
mod moved;
mod naming;
mod own_work;
pub(super) use aside::untracked_added;
pub use merge::CatchUp;
pub use naming::{HEADS, after_prefix, is_task_branch};
pub use own_work::OwnWork;
mod pin;
mod pr_units;
mod prepare;
mod remote;
mod repos;
mod restack;
pub use remote::Remote;
pub use restack::{Restacked, Theirs};
mod rewritten;
mod saved;
mod scan;
mod shared_deps;
mod solved_below;
mod squashed;
pub use brought_in::before_main_came_in;
pub use build_output::Tidy;
pub(crate) use build_output::is_marked_cache;
pub use squashed::Landed;
mod state;
mod still_ships;
mod stray;
mod submodules;

pub use artifacts::ARTIFACTS;
pub use language::{CHINESE_DOCS_REPO, NOT_CHINESE_REPO, RepoWrites, has_han};
pub use left_out::describe as describe_left_out;
pub use pin::filter_overrides;
pub use prepare::{SetupOf, SetupPlan};
pub use repos::{NO_DEFAULT, RepoOf};
pub use saved::FilesNow;
pub use state::is_build_junk;
pub use still_ships::StillShips;
pub use stray::OnBranch;
pub use submodules::UnpushedLink;
pub use undo::{Kept, Undo};

#[cfg(test)]
#[allow(clippy::many_single_char_names)]
pub(super) mod tests;
mod trials;
mod undo;
mod waited_for;
