//! The read-only code methods (§19.2–19.4): diffs per task by the branch model of §19.3, and files
//! as a task sees them. Nothing here writes to a worktree, the index or a ref.

use std::collections::{BTreeSet, HashMap};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use captain_core::Task;
use captain_core::domains::worktrees::WorktreeRecord;
use captain_protocol::{CaptainError, ErrorCode};
use serde::{Deserialize, Serialize};

use super::paths::clean_rel;
use crate::domain::{BoxFuture, Call, Domain, Registry};
use crate::domains::git::{GitOptions, Worktrees, git, git_ok};
use crate::store::Store;

mod browse;
mod changes;
mod landed;
mod not_in_result;
mod working;

mod dir;
pub use dir::{DirOut, DirParams};

pub const CODE_DEFAULT_MAX_BYTES: usize = 1024 * 1024;
/// Every diff: git's own output only, never a driver from the repository (§22.5).
const DIFF: [&str; 5] = ["diff", "--no-ext-diff", "--no-textconv", "--no-color", "-M"];
/// Files listed of a repository: a big one in full (60,000 files take about 0.1 s), under the
/// largest answer a client takes.
const TREE_LIMIT: usize = 100_000;
const TREE_BYTES: usize = 8_000_000;
/// Files listed of a plain folder, which is walked while others wait.
const PLAIN_TREE_LIMIT: usize = 20_000;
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
    /// Taken out of the index and still on disk: git's own diff calls it deleted.
    #[serde(skip)]
    off_index: bool,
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
    /// More files changed than are listed.
    cut: bool,
    note: Option<String>,
}

fn none(repo: &str, note: String) -> Computed {
    Computed {
        view: DiffView::None,
        cwd: repo.to_owned(),
        base: None,
        head: None,
        files: Vec::new(),
        cut: false,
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
        let task = self.store.query(|c| c.task_row(&p.task_id))?;
        let mut out = self.diff_of(&task, p).await?;
        // A file's patch is asked for on its own: the note belongs to the list.
        if p.path.is_none() && !self.worktrees.is_plain(&task.id)? {
            out.note = self.with_uncommitted(&task, out.note).await?;
        }
        Ok(out)
    }

    async fn diff_of(&self, task: &Task, p: &DiffParams) -> Result<CodeDiff, CaptainError> {
        let path = p.path.as_deref().map(clean_rel).transpose()?;
        let max = p.max_bytes.unwrap_or(CODE_DEFAULT_MAX_BYTES);
        if self.worktrees.is_plain(&task.id)? {
            let dir = self.worktrees.plain_path_of(&task.id)?.unwrap_or_default();
            let note = format!(
                "this tree works in no repository, so there is no diff; its files are in {dir} (capi code tree {})",
                task.id
            );
            return Ok(CodeDiff {
                task_id: task.id.clone(),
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
        let c = self.compute(&repo, &task.id, true).await?;
        let mut out = CodeDiff {
            task_id: task.id.clone(),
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
            truncated: c.cut,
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
        let (view, (files, cut)) = match head {
            Some(h) => (
                DiffView::Branch,
                (self.list_files(cwd, &[base, h], false).await?, false),
            ),
            None => (DiffView::Worktree, self.working_files(cwd, base).await?),
        };
        let c = Computed {
            view,
            cwd: cwd.to_owned(),
            base: Some(base.to_owned()),
            head: head.map(str::to_owned),
            files,
            cut,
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
        out.truncated |= cut;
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
                if c.task_row(&w.task_id)?.parent_id.as_deref() == Some(task_id) {
                    out.push(w);
                }
            }
            Ok(out)
        })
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

    // --- code.read / code.tree / code.search -----------------------------------------------------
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
mod tests;
