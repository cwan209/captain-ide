//! The read-only code methods (§19.2–19.4): diffs per task by the branch model of §19.3, and files
//! as a task sees them. Nothing here writes to a worktree, the index or a ref.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use captain_core::TaskIntent;
use captain_core::domains::worktrees::WorktreeRecord;
use captain_protocol::{CaptainError, ErrorCode};
use serde::{Deserialize, Serialize};

use super::paths::{clean_rel, inside, is_file, looks_binary};
use crate::domain::{BoxFuture, Call, Domain, Registry};
use crate::domains::git::worktrees::IntegrationMode;
use crate::domains::git::{GitOptions, Worktrees, git, git_ok, git_ok_untrimmed};
use crate::store::Store;

mod landed;

mod dir;
pub use dir::{DirOut, DirParams};

pub const CODE_DEFAULT_MAX_BYTES: usize = 1024 * 1024;
/// Every diff: git's own output only, never a driver from the repository (§22.5).
const DIFF: [&str; 5] = ["diff", "--no-ext-diff", "--no-textconv", "--no-color", "-M"];
const TREE_LIMIT: usize = 20_000;
const UNTRACKED_LIMIT: usize = 2_000;
const SEARCH_TEXT_MAX: usize = 400;
/// Files read per plain search, and the largest one: a scan, not an index.
const PLAIN_SEARCH_FILES: usize = 5_000;
const PLAIN_SEARCH_BYTES: u64 = 1_000_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum DiffView {
    Worktree,
    Branch,
    Merged,
    Tree,
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum FileStatus {
    Added,
    Modified,
    Deleted,
    Renamed,
    Copied,
    Typechange,
    Untracked,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiffFile {
    pub path: String,
    pub old_path: Option<String>,
    pub status: FileStatus,
    pub additions: Option<u64>,
    pub deletions: Option<u64>,
    pub binary: bool,
    pub tasks: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Pending {
    pub task_id: String,
    pub title: String,
    pub view: DiffView,
    pub files: Vec<DiffFile>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Overlap {
    pub path: String,
    pub task_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CodeDiff {
    pub task_id: String,
    pub view: DiffView,
    pub base: Option<String>,
    pub head: Option<String>,
    pub files: Vec<DiffFile>,
    pub pending: Vec<Pending>,
    pub overlaps: Vec<Overlap>,
    pub patch: Option<String>,
    pub truncated: bool,
    pub note: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DiffParams {
    pub task_id: String,
    pub path: Option<String>,
    pub max_bytes: Option<usize>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReadParams {
    pub task_id: Option<String>,
    pub path: String,
    pub max_bytes: Option<usize>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TreeParams {
    pub task_id: Option<String>,
    pub prefix: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SearchParams {
    pub task_id: Option<String>,
    pub query: String,
    pub prefix: Option<String>,
    pub regex: Option<bool>,
    pub ignore_case: Option<bool>,
    pub limit: Option<usize>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RootOut {
    pub kind: &'static str,
    pub rev: Option<String>,
    pub task_id: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReadOut {
    pub root: RootOut,
    pub path: String,
    pub size: u64,
    pub binary: bool,
    pub too_large: bool,
    pub content: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TreeOut {
    pub root: RootOut,
    pub files: Vec<String>,
    pub truncated: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchItem {
    pub path: String,
    pub line: u64,
    pub text: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchOut {
    pub root: RootOut,
    pub engine: &'static str,
    pub items: Vec<SearchItem>,
    pub truncated: bool,
}

#[derive(Debug, Clone)]
enum Root {
    /// plain: a tree's directory without git (§15.2), read from the file system.
    Worktree {
        cwd: String,
        task_id: String,
        plain: bool,
    },
    Revision {
        cwd: String,
        rev: String,
        task_id: Option<String>,
    },
}

impl Root {
    fn out(&self) -> RootOut {
        match self {
            Self::Worktree { task_id, .. } => RootOut {
                kind: "worktree",
                rev: None,
                task_id: Some(task_id.clone()),
            },
            Self::Revision { rev, task_id, .. } => RootOut {
                kind: "revision",
                rev: Some(rev.clone()),
                task_id: task_id.clone(),
            },
        }
    }
}

#[derive(Debug, Clone)]
struct Computed {
    view: DiffView,
    /// Where git runs: the live worktree, or the repository.
    cwd: String,
    base: Option<String>,
    /// None: the working tree.
    head: Option<String>,
    files: Vec<DiffFile>,
    note: Option<String>,
}

fn none(repo: &str, note: String) -> Computed {
    Computed {
        view: DiffView::None,
        cwd: repo.to_owned(),
        base: None,
        head: None,
        files: Vec::new(),
        note: Some(note),
    }
}

fn not_found(msg: String) -> CaptainError {
    CaptainError::new(ErrorCode::NotFound, msg)
}

#[derive(Debug)]
pub struct Code {
    store: Arc<Store>,
    worktrees: Arc<Worktrees>,
}

impl Code {
    #[must_use]
    pub fn new(store: Arc<Store>, worktrees: Arc<Worktrees>) -> Arc<Self> {
        Arc::new(Self { store, worktrees })
    }

    fn opts(&self, cwd: &str, timeout: Option<Duration>) -> GitOptions {
        GitOptions {
            timeout,
            ..self.worktrees.git_options(Path::new(cwd))
        }
    }

    async fn g(&self, cwd: &str, args: &[&str]) -> Result<String, CaptainError> {
        let mut all = vec!["--literal-pathspecs"];
        all.extend_from_slice(args);
        git_ok(Path::new(cwd), &all, &self.opts(cwd, None))
            .await
            .map_err(|e| CaptainError::new(ErrorCode::Internal, e.to_string()))
    }

    async fn raw(
        &self,
        cwd: &str,
        args: &[&str],
        timeout: Option<Duration>,
    ) -> crate::domains::proc::Output {
        let mut all = vec!["--literal-pathspecs"];
        all.extend_from_slice(args);
        git(Path::new(cwd), &all, &self.opts(cwd, timeout)).await
    }

    /// `-c` overrides that switch off every filter driver configured: reading a working tree may
    /// run a clean filter.
    async fn no_filters(&self, cwd: &str) -> Vec<String> {
        self.worktrees.no_filters(Path::new(cwd)).await
    }

    // --- code.diff -------------------------------------------------------------------------------

    pub async fn diff(&self, p: &DiffParams) -> Result<CodeDiff, CaptainError> {
        let task = self.store.query(|c| c.task_get(&p.task_id))?.task.task;
        let path = p.path.as_deref().map(clean_rel).transpose()?;
        let max = p.max_bytes.unwrap_or(CODE_DEFAULT_MAX_BYTES);
        if self.worktrees.is_plain(&task.id)? {
            let dir = self.worktrees.plain_path_of(&task.id)?.unwrap_or_default();
            let note = format!(
                "this tree works in no repository, so there is no diff; its files are in {dir} (capi code tree {})",
                task.id
            );
            return Ok(CodeDiff {
                task_id: task.id,
                view: DiffView::None,
                base: None,
                head: None,
                files: Vec::new(),
                pending: Vec::new(),
                overlaps: Vec::new(),
                patch: None,
                truncated: false,
                note: Some(note),
            });
        }
        // A tree lives in one repository (§15.1): the task's own.
        let repo = self.worktrees.repo_for(Some(&task.id)).await?;
        let children = self.child_worktrees(&task.id)?;
        if !children.is_empty() {
            return self
                .tree_diff(&repo, &task.id, &children, path.as_deref(), max)
                .await;
        }
        let c = self.compute(&repo, &task.id).await?;
        let mut out = CodeDiff {
            task_id: task.id,
            view: c.view,
            base: c.base.clone(),
            head: c
                .head
                .clone()
                .or_else(|| (c.view == DiffView::Worktree).then(|| "worktree".to_owned())),
            files: c.files.clone(),
            pending: Vec::new(),
            overlaps: Vec::new(),
            patch: None,
            truncated: false,
            note: c.note.clone(),
        };
        if let Some(path) = path
            && c.view != DiffView::None
        {
            (out.patch, out.truncated) = self.patch_of(&c, &path, max).await?;
        }
        Ok(out)
    }

    /// A diff outside a task's own view, in the same shape (`trial.diff`, §21.3): `base` against
    /// `head` in `cwd`, or against the working tree of `cwd` when `head` is `None`.
    #[allow(clippy::too_many_arguments)]
    pub async fn range_diff(
        &self,
        task_id: &str,
        cwd: &str,
        base: &str,
        head: Option<&str>,
        path: Option<&str>,
        max_bytes: Option<usize>,
        note: Option<String>,
    ) -> Result<CodeDiff, CaptainError> {
        let path = path.map(clean_rel).transpose()?;
        let max = max_bytes.unwrap_or(CODE_DEFAULT_MAX_BYTES);
        let (view, mut files) = match head {
            Some(h) => (
                DiffView::Branch,
                self.list_files(cwd, &[base, h], false).await?,
            ),
            None => (
                DiffView::Worktree,
                self.list_files(cwd, &[base], true).await?,
            ),
        };
        if head.is_none() {
            files.extend(self.untracked(cwd).await?);
        }
        let c = Computed {
            view,
            cwd: cwd.to_owned(),
            base: Some(base.to_owned()),
            head: head.map(str::to_owned),
            files,
            note,
        };
        let mut out = CodeDiff {
            task_id: task_id.to_owned(),
            view: c.view,
            base: c.base.clone(),
            head: c.head.clone().or_else(|| Some("worktree".to_owned())),
            files: c.files.clone(),
            pending: Vec::new(),
            overlaps: Vec::new(),
            patch: None,
            truncated: false,
            note: c.note.clone(),
        };
        (out.patch, out.truncated) = match path {
            Some(path) => self.patch_of(&c, &path, max).await?,
            None => self.whole_patch(&c, max).await?,
        };
        Ok(out)
    }

    /// Every text file's patch, in file order, cut at `max` bytes: a trial comparison (§21.2) is
    /// read whole, where a task's diff is read a file at a time.
    async fn whole_patch(
        &self,
        c: &Computed,
        max: usize,
    ) -> Result<(Option<String>, bool), CaptainError> {
        let mut out = String::new();
        for f in c.files.iter().filter(|f| !f.binary) {
            let left = max.saturating_sub(out.len());
            if left == 0 {
                return Ok((Some(out), true));
            }
            let (text, cut) = self.patch_of(c, &f.path, left).await?;
            if !out.is_empty() && !out.ends_with('\n') {
                out.push('\n');
            }
            out.push_str(text.as_deref().unwrap_or_default());
            if cut {
                return Ok((Some(out), true));
            }
        }
        Ok((Some(out), false))
    }

    /// The task's children that have had a worktree: the ones with a branch to show.
    fn child_worktrees(&self, task_id: &str) -> Result<Vec<WorktreeRecord>, CaptainError> {
        self.store.query(|c| {
            let mut out = Vec::new();
            for w in c.worktrees_all()? {
                if c.task_get(&w.task_id)?.task.task.parent_id.as_deref() == Some(task_id) {
                    out.push(w);
                }
            }
            Ok(out)
        })
    }

    /// The ref a task's branch is compared with: its parent's branch, else the default branch.
    async fn against(&self, repo: &str, task_id: &str) -> Result<String, CaptainError> {
        let task = self.store.query(|c| c.task_get(task_id))?.task.task;
        if let Some(parent) = &task.parent_id
            && self.worktrees.mode() == IntegrationMode::Tree
            && let Some(rec) = self.store.query(|c| c.worktree_for_task(parent))?
            && self
                .worktrees
                .branch_exists(Path::new(repo), &rec.branch)
                .await
        {
            return Ok(format!("refs/heads/{}", rec.branch));
        }
        Ok(self.worktrees.default_ref(Path::new(repo)).await)
    }

    /// Where `head` left `against`; the recorded base when git can't tell (unrelated history).
    async fn fork_point(&self, cwd: &str, against: &str, head: &str, fallback: &str) -> String {
        let r = self.raw(cwd, &["merge-base", against, head], None).await;
        let out = r.stdout.trim();
        if r.code == 0 && !out.is_empty() {
            out.to_owned()
        } else {
            fallback.to_owned()
        }
    }

    async fn live(&self, rec: Option<&WorktreeRecord>) -> bool {
        match rec {
            Some(r) if r.removed_at.is_none() => {
                self.worktrees.is_worktree(Path::new(&r.path)).await
            }
            _ => false,
        }
    }

    /// One task's own diff (no children): merged, live worktree, branch, or nothing.
    async fn compute(&self, repo: &str, task_id: &str) -> Result<Computed, CaptainError> {
        let Some(rec) = self.store.query(|c| c.worktree_for_task(task_id))? else {
            return Ok(none(repo, "no worktree yet: the task has not run".into()));
        };
        if let Some(head) = &rec.merged_sha {
            let base = self.merged_base(&rec, head)?;
            let files = self.list_files(repo, &[&base, head], false).await?;
            return Ok(Computed {
                view: DiffView::Merged,
                cwd: repo.to_owned(),
                base: Some(base),
                head: Some(head.clone()),
                files,
                note: None,
            });
        }
        let against = self.against(repo, task_id).await?;
        if self.live(Some(&rec)).await {
            let base = self
                .fork_point(&rec.path, &against, "HEAD", &rec.base_sha)
                .await;
            let mut files = self.list_files(&rec.path, &[&base], true).await?;
            files.extend(self.untracked(&rec.path).await?);
            return Ok(Computed {
                view: DiffView::Worktree,
                cwd: rec.path.clone(),
                base: Some(base),
                head: None,
                files,
                note: None,
            });
        }
        if self
            .worktrees
            .branch_exists(Path::new(repo), &rec.branch)
            .await
        {
            let head = self
                .g(repo, &["rev-parse", &format!("refs/heads/{}", rec.branch)])
                .await?;
            let base = self.fork_point(repo, &against, &head, &rec.base_sha).await;
            let files = self.list_files(repo, &[&base, &head], false).await?;
            return Ok(Computed {
                view: DiffView::Branch,
                cwd: repo.to_owned(),
                base: Some(base),
                head: Some(head),
                files,
                note: None,
            });
        }
        Ok(none(repo, format!("branch {} is gone", rec.branch)))
    }

    /// §19.3 parent view: the whole branch, files marked by child, unmerged children listed apart.
    #[allow(clippy::too_many_lines)]
    async fn tree_diff(
        &self,
        repo: &str,
        task_id: &str,
        children: &[WorktreeRecord],
        path: Option<&str>,
        max: usize,
    ) -> Result<CodeDiff, CaptainError> {
        let direct = self.worktrees.mode() == IntegrationMode::Direct;
        let own = self.store.query(|c| c.worktree_for_task(task_id))?;
        let mut whole: Option<Computed> = None;
        if let Some(own) = &own {
            if let (Some(head), false) = (&own.merged_sha, direct) {
                // Merged into its own parent: the branch now sits on the parent's, so a
                // fork-point diff is empty. Its merge commit holds the whole subtree's work, as
                // for a merged leaf.
                let base = self.merged_base(own, head)?;
                whole = Some(Computed {
                    view: DiffView::Tree,
                    cwd: repo.to_owned(),
                    files: self.list_files(repo, &[&base, head], false).await?,
                    base: Some(base),
                    head: Some(head.clone()),
                    note: None,
                });
            } else if self
                .worktrees
                .branch_exists(Path::new(repo), &own.branch)
                .await
            {
                let head = self
                    .g(repo, &["rev-parse", &format!("refs/heads/{}", own.branch)])
                    .await?;
                let against = self.against(repo, task_id).await?;
                let base = self.fork_point(repo, &against, &head, &own.base_sha).await;
                whole = Some(Computed {
                    view: DiffView::Tree,
                    cwd: repo.to_owned(),
                    files: self.list_files(repo, &[&base, &head], false).await?,
                    base: Some(base),
                    head: Some(head),
                    note: None,
                });
            }
        }

        // Which children changed each file: merged ones mark the branch's files, all count for
        // overlaps. Insertion-ordered sets, as JS Sets are.
        let mut merged: HashMap<String, Vec<String>> = HashMap::new();
        let mut by_file: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let touch = |m: &mut HashMap<String, Vec<String>>, file: &str, id: &str| {
            let s = m.entry(file.to_owned()).or_default();
            if !s.iter().any(|x| x == id) {
                s.push(id.to_owned());
            }
        };
        let touch_b = |m: &mut BTreeMap<String, Vec<String>>, file: &str, id: &str| {
            let s = m.entry(file.to_owned()).or_default();
            if !s.iter().any(|x| x == id) {
                s.push(id.to_owned());
            }
        };
        let mut pending = Vec::new();
        // One file's patch needs only the whole branch: the subtasks' own diffs (pending,
        // overlaps, who changed what) cost a full diff each, ~25 git runs per call on a
        // five-subtask tree, and the desktop asks this for every file it fetches ahead.
        let children = if path.is_some() { &[][..] } else { children };
        for child in children {
            let task = self.store.query(|c| c.task_get(&child.task_id))?.task.task;
            if let (Some(sha), false) = (&child.merged_sha, direct) {
                let parent = format!("{sha}^1");
                let mut args: Vec<&str> = DIFF.to_vec();
                args.extend(["--name-only", "-z", &parent, sha]);
                let names = self.g(repo, &args).await?;
                for f in names.split('\0').filter(|f| !f.is_empty()) {
                    touch_b(&mut by_file, f, &task.id);
                    touch(&mut merged, f, &task.id);
                }
                continue;
            }
            if task.intent == TaskIntent::Cancelled {
                continue;
            }
            let c = self.compute(repo, &task.id).await?;
            if c.view == DiffView::None {
                continue;
            }
            for f in &c.files {
                touch_b(&mut by_file, &f.path, &task.id);
            }
            pending.push(Pending {
                task_id: task.id,
                title: task.title,
                view: c.view,
                files: c.files,
            });
        }

        let files = whole
            .as_ref()
            .map(|w| w.files.clone())
            .unwrap_or_default()
            .into_iter()
            .map(|f| {
                let tasks = merged
                    .get(&f.path)
                    .or_else(|| merged.get(f.old_path.as_deref().unwrap_or_default()))
                    .cloned()
                    .unwrap_or_default();
                DiffFile { tasks, ..f }
            })
            .collect();
        let overlaps = by_file
            .into_iter()
            .filter(|(_, ids)| ids.len() > 1)
            .map(|(path, task_ids)| Overlap { path, task_ids })
            .collect();
        let note = if direct {
            Some(
                "git.integration is direct: no combined diff, each subtask is listed on its own"
                    .to_owned(),
            )
        } else if whole.is_none() {
            Some("this task has no branch yet".to_owned())
        } else {
            None
        };
        let mut out = CodeDiff {
            task_id: task_id.to_owned(),
            view: DiffView::Tree,
            base: whole.as_ref().and_then(|w| w.base.clone()),
            head: whole.as_ref().and_then(|w| w.head.clone()),
            files,
            pending,
            overlaps,
            patch: None,
            truncated: false,
            note,
        };
        if let (Some(path), Some(w)) = (path, &whole) {
            (out.patch, out.truncated) = self.patch_of(w, path, max).await?;
        }
        Ok(out)
    }

    /// `git diff --name-status` and `--numstat` of one range, joined by path.
    async fn list_files(
        &self,
        cwd: &str,
        range: &[&str],
        working_tree: bool,
    ) -> Result<Vec<DiffFile>, CaptainError> {
        let safe = if working_tree {
            self.no_filters(cwd).await
        } else {
            Vec::new()
        };
        let run = |fmt: &'static str| {
            let mut args: Vec<&str> = safe.iter().map(String::as_str).collect();
            args.push("--literal-pathspecs");
            args.extend(DIFF);
            args.push(fmt);
            args.push("-z");
            args.extend_from_slice(range);
            let opts = self.opts(cwd, None);
            async move {
                git_ok(Path::new(cwd), &args, &opts)
                    .await
                    .map_err(|e| CaptainError::new(ErrorCode::Internal, e.to_string()))
            }
        };
        let (names, nums) = tokio::join!(run("--name-status"), run("--numstat"));
        let stats = parse_numstat(&nums?);
        Ok(parse_name_status(&names?)
            .into_iter()
            .map(|(path, old_path, status)| {
                let n = stats.get(&path);
                let binary = n.is_some_and(|n| n.2);
                DiffFile {
                    additions: (!binary).then(|| n.map_or(0, |n| n.0)),
                    deletions: (!binary).then(|| n.map_or(0, |n| n.1)),
                    path,
                    old_path,
                    status,
                    binary,
                    tasks: Vec::new(),
                }
            })
            .collect())
    }

    /// Untracked files of a live worktree, counted as all-new lines.
    async fn untracked(&self, cwd: &str) -> Result<Vec<DiffFile>, CaptainError> {
        let out = self
            .g(cwd, &["ls-files", "-z", "--others", "--exclude-standard"])
            .await?;
        let mut files = Vec::new();
        for path in out.split('\0').take(UNTRACKED_LIMIT) {
            if path.is_empty() {
                continue;
            }
            let mut additions = None;
            let mut binary = false;
            // A link out of the worktree or a file gone meanwhile: listed, not counted.
            if let Ok(real) = inside(Path::new(cwd), path)
                && let Ok(meta) = std::fs::metadata(&real)
                && meta.is_file()
                && meta.len() <= CODE_DEFAULT_MAX_BYTES as u64
                && let Ok(buf) = std::fs::read(&real)
            {
                binary = looks_binary(&buf);
                if !binary {
                    let text = String::from_utf8_lossy(&buf);
                    additions = Some(if text.is_empty() {
                        0
                    } else {
                        let lines = text.split('\n').count() as u64;
                        lines - u64::from(text.ends_with('\n'))
                    });
                }
            }
            files.push(DiffFile {
                path: path.to_owned(),
                old_path: None,
                status: FileStatus::Untracked,
                additions,
                deletions: (!binary).then_some(0),
                binary,
                tasks: Vec::new(),
            });
        }
        Ok(files)
    }

    async fn patch_of(
        &self,
        c: &Computed,
        path: &str,
        max: usize,
    ) -> Result<(Option<String>, bool), CaptainError> {
        let Some(f) = c
            .files
            .iter()
            .find(|x| x.path == path || x.old_path.as_deref() == Some(path))
        else {
            return Err(not_found(format!("{path} is not in this diff")));
        };
        if f.binary {
            return Ok((None, false));
        }
        let text = if f.status == FileStatus::Untracked {
            inside(Path::new(&c.cwd), &f.path)?;
            let safe = self.no_filters(&c.cwd).await;
            let mut args: Vec<&str> = safe.iter().map(String::as_str).collect();
            args.extend([
                "diff",
                "--no-index",
                "--no-ext-diff",
                "--no-textconv",
                "--no-color",
                "--",
                "/dev/null",
                &f.path,
            ]);
            // --no-index exits 1 when the files differ, which is the point here.
            let r = git(Path::new(&c.cwd), &args, &self.opts(&c.cwd, None)).await;
            if r.code > 1 {
                return Err(CaptainError::new(
                    ErrorCode::Internal,
                    format!("git diff failed: {}", r.stderr.trim()),
                ));
            }
            r.stdout
        } else {
            let base = c.base.clone().unwrap_or_else(|| "HEAD".into());
            let safe = if c.head.is_none() {
                self.no_filters(&c.cwd).await
            } else {
                Vec::new()
            };
            let mut args: Vec<&str> = safe.iter().map(String::as_str).collect();
            args.push("--literal-pathspecs");
            args.extend(DIFF);
            args.push(&base);
            if let Some(h) = &c.head {
                args.push(h);
            }
            args.push("--");
            if let Some(old) = &f.old_path {
                args.push(old);
            }
            args.push(&f.path);
            // Not git_ok(): it trims, and a patch's last context line can be a single space.
            git_ok_untrimmed(Path::new(&c.cwd), &args, &self.opts(&c.cwd, None))
                .await
                .map_err(|e| CaptainError::new(ErrorCode::Internal, e.to_string()))?
        };
        if text.len() <= max {
            return Ok((Some(text), false));
        }
        // Cut on a char boundary: a split character would be U+FFFD, which TS drops.
        let mut end = max;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        Ok((text.get(..end).map(str::to_owned), true))
    }

    // --- code.read / code.tree / code.search -----------------------------------------------------

    /// A task's live worktree, else its branch (or merge commit); without a task, the default
    /// branch.
    async fn root(&self, task_ref: Option<&str>) -> Result<Root, CaptainError> {
        if let Some(r) = task_ref
            && let Some(plain) = self.worktrees.plain_path_of(r)?
        {
            let task = self.store.query(|c| c.task_get(r))?.task.task;
            if !Path::new(&plain).is_dir() {
                return Err(not_found(format!("task {} has no files yet", task.id))
                    .with_hint("its directory is made when it first runs"));
            }
            return Ok(Root::Worktree {
                cwd: plain,
                task_id: task.id,
                plain: true,
            });
        }
        let Some(r) = task_ref else {
            let repo = self.worktrees.repo_for(None).await?;
            let default = self.worktrees.default_ref(Path::new(&repo)).await;
            let rev = self
                .g(&repo, &["rev-parse", &format!("{default}^{{commit}}")])
                .await?;
            return Ok(Root::Revision {
                cwd: repo,
                rev,
                task_id: None,
            });
        };
        let task = self.store.query(|c| c.task_get(r))?.task.task;
        let repo = self.worktrees.repo_for(Some(&task.id)).await?;
        let rec = self.store.query(|c| c.worktree_for_task(&task.id))?;
        if self.live(rec.as_ref()).await {
            return Ok(Root::Worktree {
                cwd: rec.map_or(repo, |r| r.path),
                task_id: task.id,
                plain: false,
            });
        }
        if let Some(rec) = rec
            && self
                .worktrees
                .branch_exists(Path::new(&repo), &rec.branch)
                .await
        {
            let rev = self
                .g(&repo, &["rev-parse", &format!("refs/heads/{}", rec.branch)])
                .await?;
            return Ok(Root::Revision {
                cwd: repo,
                rev,
                task_id: Some(task.id),
            });
        }
        Err(
            not_found(format!("task {} has no worktree or branch yet", task.id))
                .with_hint("it gets one when it first runs"),
        )
    }

    pub async fn read(&self, p: &ReadParams) -> Result<ReadOut, CaptainError> {
        let rel = clean_rel(&p.path)?;
        let max = p.max_bytes.unwrap_or(CODE_DEFAULT_MAX_BYTES) as u64;
        let r = self.root(p.task_id.as_deref()).await?;
        let out = |size: u64, binary: bool, too_large: bool, content: Option<String>| ReadOut {
            root: r.out(),
            path: rel.clone(),
            size,
            binary,
            too_large,
            content,
        };
        match &r {
            Root::Worktree { cwd, .. } => {
                let file = inside(Path::new(cwd), &rel)?;
                if !is_file(&file) {
                    return Err(CaptainError::new(
                        ErrorCode::Validation,
                        format!("{rel} is not a file"),
                    ));
                }
                let size = std::fs::metadata(&file)
                    .map_err(|e| not_found(format!("{rel}: {e}")))?
                    .len();
                if size > max {
                    return Ok(out(size, false, true, None));
                }
                let buf = std::fs::read(&file).map_err(|e| not_found(format!("{rel}: {e}")))?;
                let binary = looks_binary(&buf);
                let content = (!binary).then(|| String::from_utf8_lossy(&buf).into_owned());
                Ok(out(size, binary, false, content))
            }
            Root::Revision { cwd, rev, .. } => {
                let obj = format!("{rev}:{rel}");
                let kind = self.raw(cwd, &["cat-file", "-t", &obj], None).await;
                if kind.code != 0 {
                    return Err(not_found(format!("no such file: {rel}")));
                }
                if kind.stdout.trim() != "blob" {
                    return Err(CaptainError::new(
                        ErrorCode::Validation,
                        format!("{rel} is not a file"),
                    ));
                }
                let size: u64 = self
                    .g(cwd, &["cat-file", "-s", &obj])
                    .await?
                    .parse()
                    .unwrap_or(0);
                if size > max {
                    return Ok(out(size, false, true, None));
                }
                // Not g(): it trims, and a file's last newline is part of it.
                let raw = self.raw(cwd, &["cat-file", "blob", &obj], None).await;
                if raw.code != 0 {
                    return Err(CaptainError::new(
                        ErrorCode::Internal,
                        format!("git cat-file failed: {}", raw.stderr.trim()),
                    ));
                }
                let binary = looks_binary(raw.stdout.as_bytes());
                Ok(out(size, binary, false, (!binary).then_some(raw.stdout)))
            }
        }
    }

    pub async fn tree(&self, p: &TreeParams) -> Result<TreeOut, CaptainError> {
        let prefix = p.prefix.as_deref().map(clean_rel).transpose()?;
        let r = self.root(p.task_id.as_deref()).await?;
        let mut args: Vec<&str> = Vec::new();
        let all: Vec<String> = match &r {
            Root::Worktree {
                cwd, plain: true, ..
            } => Worktrees::list_plain(Path::new(cwd), TREE_LIMIT + 1)
                .into_iter()
                .filter(|f| under(f, prefix.as_deref()))
                .collect(),
            Root::Worktree { cwd, .. } => {
                args.extend([
                    "ls-files",
                    "-z",
                    "--cached",
                    "--others",
                    "--exclude-standard",
                    "--",
                ]);
                args.extend(prefix.as_deref());
                sorted_unique(&self.g(cwd, &args).await?)
            }
            Root::Revision { cwd, rev, .. } => {
                args.extend(["ls-tree", "-r", "-z", "--name-only", rev, "--"]);
                args.extend(prefix.as_deref());
                sorted_unique(&self.g(cwd, &args).await?)
            }
        };
        Ok(TreeOut {
            root: r.out(),
            truncated: all.len() > TREE_LIMIT,
            files: all.into_iter().take(TREE_LIMIT).collect(),
        })
    }

    pub async fn search(&self, p: &SearchParams) -> Result<SearchOut, CaptainError> {
        let prefix = p.prefix.as_deref().map(clean_rel).transpose()?;
        let limit = p.limit.unwrap_or(200);
        let r = self.root(p.task_id.as_deref()).await?;
        if let Root::Worktree {
            cwd, plain: true, ..
        } = &r
        {
            return self.search_plain(&r, cwd, p, prefix.as_deref(), limit);
        }
        let max_count = format!("--max-count={}", limit + 1);
        let mut args = vec![
            "grep",
            "-n",
            "-I",
            "--null",
            "--no-color",
            "--no-textconv",
            &max_count,
            if p.regex == Some(true) { "-E" } else { "-F" },
        ];
        if p.ignore_case == Some(true) {
            args.push("-i");
        }
        let (cwd, lead) = match &r {
            Root::Worktree { cwd, .. } => {
                args.push("--untracked");
                args.extend(["-e", &p.query]);
                (cwd, String::new())
            }
            Root::Revision { cwd, rev, .. } => {
                args.extend(["-e", &p.query, rev]);
                (cwd, format!("{rev}:"))
            }
        };
        args.push("--");
        args.extend(prefix.as_deref());
        let res = self.raw(cwd, &args, Some(Duration::from_secs(15))).await;
        // 1: no match. Anything else is a bad pattern or a timeout.
        if res.code > 1 {
            let why = res.stderr.trim();
            return Err(CaptainError::new(
                ErrorCode::Validation,
                format!(
                    "search failed: {}",
                    if why.is_empty() { "timed out" } else { why }
                ),
            ));
        }
        let mut items = Vec::new();
        for rec in res.stdout.split('\n') {
            let mut parts = rec.split('\0');
            let (Some(file), Some(line)) = (parts.next(), parts.next()) else {
                continue;
            };
            let rest: Vec<&str> = parts.collect();
            if rest.is_empty() {
                continue;
            }
            let Ok(n) = line.parse::<u64>() else { continue };
            if n < 1 {
                continue;
            }
            let path = file.strip_prefix(lead.as_str()).unwrap_or(file);
            items.push(SearchItem {
                path: path.to_owned(),
                line: n,
                text: crate::domains::text::utf16_prefix(&rest.join("\0"), SEARCH_TEXT_MAX)
                    .to_owned(),
            });
        }
        Ok(SearchOut {
            root: r.out(),
            engine: "git-grep",
            truncated: items.len() > limit,
            items: items.into_iter().take(limit).collect(),
        })
    }

    /// code.search in a plain directory (§15.2): a line scan of text files, no git.
    fn search_plain(
        &self,
        r: &Root,
        cwd: &str,
        p: &SearchParams,
        prefix: Option<&str>,
        limit: usize,
    ) -> Result<SearchOut, CaptainError> {
        let pattern = if p.regex == Some(true) {
            p.query.clone()
        } else {
            regex::escape(&p.query)
        };
        let re = regex::RegexBuilder::new(&pattern)
            .case_insensitive(p.ignore_case == Some(true))
            .build()
            .map_err(|e| CaptainError::new(ErrorCode::Validation, format!("search failed: {e}")))?;
        let mut items = Vec::new();
        for f in Worktrees::list_plain(Path::new(cwd), PLAIN_SEARCH_FILES)
            .into_iter()
            .filter(|f| under(f, prefix))
        {
            if items.len() > limit {
                break;
            }
            let Ok(real) = inside(Path::new(cwd), &f) else {
                continue;
            };
            let Ok(meta) = std::fs::metadata(&real) else {
                continue;
            };
            if !meta.is_file() || meta.len() > PLAIN_SEARCH_BYTES {
                continue;
            }
            let Ok(buf) = std::fs::read(&real) else {
                continue;
            };
            if looks_binary(&buf) {
                continue;
            }
            let text = String::from_utf8_lossy(&buf);
            for (i, line) in text.split('\n').enumerate() {
                if items.len() > limit {
                    break;
                }
                if re.is_match(line) {
                    items.push(SearchItem {
                        path: f.clone(),
                        line: i as u64 + 1,
                        text: crate::domains::text::utf16_prefix(line, SEARCH_TEXT_MAX).to_owned(),
                    });
                }
            }
        }
        let _ = self;
        Ok(SearchOut {
            root: r.out(),
            engine: "scan",
            truncated: items.len() > limit,
            items: items.into_iter().take(limit).collect(),
        })
    }
}

fn under(f: &str, prefix: Option<&str>) -> bool {
    prefix.is_none_or(|u| f == u || f.starts_with(&format!("{u}/")))
}

fn sorted_unique(out: &str) -> Vec<String> {
    out.split('\0')
        .filter(|f| !f.is_empty())
        .map(str::to_owned)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

fn status_of(code: &str) -> FileStatus {
    match code.chars().next() {
        Some('A') => FileStatus::Added,
        Some('D') => FileStatus::Deleted,
        Some('R') => FileStatus::Renamed,
        Some('C') => FileStatus::Copied,
        Some('T') => FileStatus::Typechange,
        _ => FileStatus::Modified,
    }
}

/// `--name-status -z`: `X\0path\0`, or `R100\0old\0new\0` for renames and copies.
#[must_use]
pub fn parse_name_status(out: &str) -> Vec<(String, Option<String>, FileStatus)> {
    let tok: Vec<&str> = out.split('\0').collect();
    let mut files = Vec::new();
    let mut i = 0;
    while i < tok.len() {
        let code = tok[i];
        i += 1;
        if code.is_empty() {
            continue;
        }
        let status = status_of(code);
        let next = |i: &mut usize| {
            let t = tok.get(*i).copied().unwrap_or_default().to_owned();
            *i += 1;
            t
        };
        if matches!(status, FileStatus::Renamed | FileStatus::Copied) {
            let old = next(&mut i);
            let path = next(&mut i);
            files.push((path, Some(old), status));
        } else {
            files.push((next(&mut i), None, status));
        }
    }
    files.retain(|f| !f.0.is_empty());
    files
}

/// `--numstat -z`: `a\td\tpath\0`, or `a\td\t\0old\0new\0` for renames; `-` counts mean binary.
#[must_use]
pub fn parse_numstat(out: &str) -> HashMap<String, (u64, u64, bool)> {
    let tok: Vec<&str> = out.split('\0').collect();
    let mut stats = HashMap::new();
    let mut i = 0;
    while i < tok.len() {
        let rec = tok[i];
        i += 1;
        if rec.is_empty() {
            continue;
        }
        let mut cols = rec.splitn(3, '\t');
        let a = cols.next().unwrap_or_default();
        let d = cols.next().unwrap_or_default();
        let mut name = cols.next().unwrap_or_default().to_owned();
        if name.is_empty() {
            i += 1; // old path
            tok.get(i)
                .copied()
                .unwrap_or_default()
                .clone_into(&mut name);
            i += 1;
        }
        let binary = a == "-" || d == "-";
        stats.insert(
            name,
            (
                if binary { 0 } else { a.parse().unwrap_or(0) },
                if binary { 0 } else { d.parse().unwrap_or(0) },
                binary,
            ),
        );
    }
    stats
}

impl Domain for Code {
    fn name(&self) -> &'static str {
        "code"
    }

    fn register(self: Arc<Self>, reg: &mut Registry) -> Result<(), CaptainError> {
        let me = Arc::clone(&self);
        reg.method("code.diff", move |p: DiffParams, _: Call| {
            let me = Arc::clone(&me);
            async move { me.diff(&p).await }
        })?;
        let me = Arc::clone(&self);
        reg.method("code.read", move |p: ReadParams, _: Call| {
            let me = Arc::clone(&me);
            async move { me.read(&p).await }
        })?;
        let me = Arc::clone(&self);
        reg.method("code.tree", move |p: TreeParams, _: Call| {
            let me = Arc::clone(&me);
            async move { me.tree(&p).await }
        })?;
        let me = Arc::clone(&self);
        reg.method("code.search", move |p: SearchParams, _: Call| {
            let me = Arc::clone(&me);
            async move { me.search(&p).await }
        })?;
        let me = Arc::clone(&self);
        reg.method("code.dir", move |p: DirParams, _: Call| {
            let me = Arc::clone(&me);
            async move { me.dir(&p).await }
        })
    }

    fn start(self: Arc<Self>) -> BoxFuture<'static, Result<(), CaptainError>> {
        Box::pin(async { Ok(()) })
    }

    fn stop(self: Arc<Self>) -> BoxFuture<'static, ()> {
        Box::pin(async {})
    }
}

#[cfg(test)]
#[allow(clippy::many_single_char_names)]
mod tests {
    use super::*;
    use crate::testkit::{Harness, commit_file, create, set_intent, sh_git};
    use captain_core::TaskIntent;
    use serde_json::json;
    use std::fs;

    #[test]
    fn name_status_and_numstat_parse_renames() {
        let ns = parse_name_status("M\0a.txt\0R100\0old.txt\0new.txt\0A\0b c\0");
        assert_eq!(ns.len(), 3);
        assert_eq!(ns[1].0, "new.txt");
        assert_eq!(ns[1].1.as_deref(), Some("old.txt"));
        assert_eq!(ns[1].2, FileStatus::Renamed);
        let st = parse_numstat("1\t2\ta.txt\0-\t-\tbin\0\x33\t0\t\0old.txt\0new.txt\0");
        assert_eq!(st["a.txt"], (1, 2, false));
        assert_eq!(st["bin"], (0, 0, true));
        assert_eq!(st["new.txt"], (3, 0, false));
    }

    async fn task(h: &Harness, title: &str) -> String {
        h.ok("task.create", json!({"title": title, "brief": "b"}))
            .await["task"]["id"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    async fn err(h: &Harness, method: &str, params: serde_json::Value) -> ErrorCode {
        h.user(method, params).await.unwrap_err().code
    }

    #[tokio::test]
    async fn a_patch_keeps_its_trailing_blank_context_line() {
        // Desktop dogfood #588: trimmed git output lost a last context line that is one space, and
        // the hunk no longer matched its header.
        let h = Harness::new(true).await;
        commit_file(&h.ws, "m.py", "a\nb\n\n");
        let t = task(&h, "a").await;
        let wt = h.domains.worktrees.ensure(&t).await.unwrap();
        fs::write(Path::new(&wt.path).join("m.py"), "A\nb\n\n").unwrap();
        let d = h
            .ok("code.diff", json!({"taskId": t, "path": "m.py"}))
            .await;
        let patch = d["patch"].as_str().unwrap();
        assert!(
            patch.ends_with("@@ -1,3 +1,3 @@\n-a\n+A\n b\n \n"),
            "{patch:?}"
        );
    }

    #[tokio::test]
    async fn diff_none_then_worktree_then_branch() {
        let h = Harness::new(true).await;
        let t = task(&h, "a").await;
        assert_eq!(
            h.ok("code.diff", json!({"taskId": t})).await["view"],
            "none"
        );

        let wt = h.domains.worktrees.ensure(&t).await.unwrap();
        let p = Path::new(&wt.path);
        commit_file(p, "one.txt", "1\n");
        fs::write(p.join("README.md"), "hello\nmore\n").unwrap();
        fs::write(p.join("new.txt"), "a\nb\nc").unwrap();
        let live = h.ok("code.diff", json!({"taskId": t})).await;
        assert_eq!(live["view"], "worktree");
        assert_eq!(live["base"], sh_git(&h.ws, &["rev-parse", "main"]));
        let files: Vec<(String, String, u64)> = live["files"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| {
                (
                    f["path"].as_str().unwrap().to_owned(),
                    f["status"].as_str().unwrap().to_owned(),
                    f["additions"].as_u64().unwrap(),
                )
            })
            .collect();
        assert_eq!(
            files,
            vec![
                ("README.md".into(), "modified".into(), 1),
                ("one.txt".into(), "added".into(), 1),
                ("new.txt".into(), "untracked".into(), 3),
            ]
        );
        let one = h
            .ok("code.diff", json!({"taskId": t, "path": "new.txt"}))
            .await;
        assert!(one["patch"].as_str().unwrap().contains("+c"));
        let cut = h
            .ok(
                "code.diff",
                json!({"taskId": t, "path": "README.md", "maxBytes": 20}),
            )
            .await;
        assert_eq!(cut["truncated"], true);
        assert!(cut["patch"].as_str().unwrap().len() <= 20);

        h.domains.worktrees.remove(p, true).await.unwrap();
        let branch = h.ok("code.diff", json!({"taskId": t})).await;
        assert_eq!(branch["view"], "branch");
        assert_eq!(branch["files"][0]["path"], "one.txt");
        assert_eq!(branch["files"].as_array().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn a_filter_driver_never_runs_while_reading_a_worktree() {
        let h = Harness::new(true).await;
        let t = task(&h, "a").await;
        let wt = h.domains.worktrees.ensure(&t).await.unwrap();
        let p = Path::new(&wt.path);
        let marker = h.dir.path().join("PWNED");
        commit_file(p, ".gitattributes", "*.txt filter=evil\n");
        sh_git(
            p,
            &[
                "config",
                "filter.evil.clean",
                &format!("touch {}; cat", marker.display()),
            ],
        );
        sh_git(p, &["config", "filter.evil.required", "true"]);
        fs::write(p.join("x.txt"), "x\n").unwrap();
        sh_git(p, &["add", "-N", "x.txt"]);
        fs::write(p.join("x.txt"), "xy\n").unwrap();
        let d = h
            .ok("code.diff", json!({"taskId": t, "path": "x.txt"}))
            .await;
        assert!(d["patch"].as_str().unwrap().contains("+xy"), "{d}");
        assert!(!marker.exists());
    }

    #[tokio::test]
    async fn worktree_read_tree_search() {
        let h = Harness::new(true).await;
        let t = task(&h, "a").await;
        let wt = h.domains.worktrees.ensure(&t).await.unwrap();
        let p = Path::new(&wt.path);
        fs::create_dir_all(p.join("src")).unwrap();
        fs::write(p.join("src/a.ts"), "export const a = 1;\n// TODO later\n").unwrap();
        fs::write(p.join("big.txt"), "x".repeat(2000)).unwrap();
        fs::write(p.join("bin.dat"), [1u8, 0, 2]).unwrap();
        let outside = h.dir.path().join("outside");
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("secret"), "key\n").unwrap();
        std::os::unix::fs::symlink(&outside, p.join("out")).unwrap();

        let r = h
            .ok("code.read", json!({"taskId": t, "path": "src/a.ts"}))
            .await;
        assert_eq!(r["root"]["kind"], "worktree");
        assert_eq!(r["root"]["taskId"], t.as_str());
        assert_eq!(r["binary"], false);
        assert!(r["content"].as_str().unwrap().contains("TODO"));
        let big = h
            .ok(
                "code.read",
                json!({"taskId": t, "path": "big.txt", "maxBytes": 1000}),
            )
            .await;
        assert_eq!(big["tooLarge"], true);
        assert!(big["content"].is_null());
        assert_eq!(big["size"], 2000);
        let bin = h
            .ok("code.read", json!({"taskId": t, "path": "bin.dat"}))
            .await;
        assert_eq!(bin["binary"], true);
        assert!(bin["content"].is_null());
        for path in ["out/secret", "out/nope"] {
            assert_eq!(
                err(&h, "code.read", json!({"taskId": t, "path": path})).await,
                ErrorCode::Forbidden,
                "{path}"
            );
        }
        std::os::unix::fs::symlink("/no/such/place", p.join("dangling")).unwrap();
        assert_eq!(
            err(&h, "code.read", json!({"taskId": t, "path": "dangling"})).await,
            ErrorCode::Forbidden
        );
        assert_eq!(
            err(&h, "code.read", json!({"taskId": t, "path": "src"})).await,
            ErrorCode::Validation
        );
        assert_eq!(
            err(&h, "code.read", json!({"taskId": t, "path": "missing.ts"})).await,
            ErrorCode::NotFound
        );

        let tree = h
            .ok("code.tree", json!({"taskId": t, "prefix": "src"}))
            .await;
        assert_eq!(tree["files"], json!(["src/a.ts"]));
        let hits = h
            .ok(
                "code.search",
                json!({"taskId": t, "query": "todo", "ignoreCase": true}),
            )
            .await;
        assert_eq!(
            hits["items"],
            json!([{"path": "src/a.ts", "line": 2, "text": "// TODO later"}])
        );
        let re = h
            .ok(
                "code.search",
                json!({"taskId": t, "query": "const [a-z] =", "regex": true}),
            )
            .await;
        assert_eq!(re["items"][0]["path"], "src/a.ts");
        assert_eq!(re["items"].as_array().unwrap().len(), 1);
        assert_eq!(
            err(
                &h,
                "code.search",
                json!({"taskId": t, "query": "(", "regex": true})
            )
            .await,
            ErrorCode::Validation
        );
    }

    #[tokio::test]
    async fn without_a_task_reads_the_default_branch() {
        let h = Harness::new(true).await;
        for i in 0..5 {
            fs::write(h.ws.join(format!("f{i}.txt")), "hit\n").unwrap();
        }
        sh_git(&h.ws, &["add", "-A"]);
        sh_git(&h.ws, &["commit", "-q", "-m", "files"]);
        // An uncommitted change in the person's checkout is not what the repository says.
        fs::write(h.ws.join("README.md"), "local edit\n").unwrap();

        let r = h.ok("code.read", json!({"path": "README.md"})).await;
        assert_eq!(
            r["root"],
            json!({"kind": "revision", "rev": sh_git(&h.ws, &["rev-parse", "main"]), "taskId": null})
        );
        assert_eq!(r["content"], "hello\n");
        assert_eq!(
            err(&h, "code.read", json!({"path": "nope"})).await,
            ErrorCode::NotFound
        );
        let hits = h
            .ok("code.search", json!({"query": "hit", "limit": 3}))
            .await;
        assert_eq!(hits["items"].as_array().unwrap().len(), 3);
        assert_eq!(hits["truncated"], true);
        let tree = h.ok("code.tree", json!({})).await;
        assert!(tree["files"].as_array().unwrap().contains(&json!("f4.txt")));
        let none = task(&h, "never ran").await;
        assert_eq!(
            err(&h, "code.tree", json!({"taskId": none})).await,
            ErrorCode::NotFound
        );
    }

    #[tokio::test]
    async fn a_parent_shows_merged_pending_and_overlaps() {
        let h = Harness::new(true).await;
        let root = task(&h, "root").await;
        let child = |title: &str| create(&h.store, json!({"title": title, "parentId": root})).id;
        let a = child("a");
        let b = child("b");
        let c = child("c");
        let wa = h.domains.worktrees.ensure(&a).await.unwrap();
        commit_file(Path::new(&wa.path), "shared.txt", "a\n");
        h.domains.worktrees.scan_commits(&a, None).await.unwrap();
        set_intent(&h.store, &a, TaskIntent::Done);
        h.domains.worktrees.integrate(&root).await.unwrap();
        let wb = h.domains.worktrees.ensure(&b).await.unwrap();
        commit_file(Path::new(&wb.path), "shared.txt", "a\nb\n");
        child("never run");
        // c's worktree exists but it changed nothing yet.
        h.domains.worktrees.ensure(&c).await.unwrap();

        let d = h.ok("code.diff", json!({"taskId": root})).await;
        assert_eq!(d["view"], "tree", "{d}");
        assert_eq!(d["files"].as_array().unwrap().len(), 1, "{d}");
        assert_eq!(d["files"][0]["path"], "shared.txt");
        assert_eq!(d["files"][0]["tasks"], json!([a]));
        let pending: Vec<(String, String, Vec<String>)> = d["pending"]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| {
                (
                    x["taskId"].as_str().unwrap().to_owned(),
                    x["view"].as_str().unwrap().to_owned(),
                    x["files"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|f| f["path"].as_str().unwrap().to_owned())
                        .collect(),
                )
            })
            .collect();
        assert_eq!(
            pending,
            vec![
                (b.clone(), "worktree".into(), vec!["shared.txt".into()]),
                (c.clone(), "worktree".into(), vec![]),
            ]
        );
        assert_eq!(
            d["overlaps"],
            json!([{"path": "shared.txt", "taskIds": [a, b]}])
        );

        let merged = h.ok("code.diff", json!({"taskId": a})).await;
        assert_eq!(merged["view"], "merged");
        assert_eq!(
            merged["base"],
            format!("{}^1", merged["head"].as_str().unwrap())
        );
        let one = h
            .ok("code.diff", json!({"taskId": root, "path": "shared.txt"}))
            .await;
        assert!(one["patch"].as_str().unwrap().contains("+a"));
        // With a path only that patch is worked out: no subtask diffs.
        assert_eq!(one["pending"], json!([]), "{one}");
        assert_eq!(one["overlaps"], json!([]), "{one}");
        assert_eq!(
            err(&h, "code.diff", json!({"taskId": root, "path": "nope.txt"})).await,
            ErrorCode::NotFound
        );
    }
}
