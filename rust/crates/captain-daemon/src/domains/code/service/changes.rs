//! What a task changed: its files, with counts, and one file's patch.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;

use captain_core::TaskIntent;
use captain_core::domains::worktrees::WorktreeRecord;
use captain_protocol::{CaptainError, ErrorCode};

use super::{
    Code, CodeDiff, Computed, DIFF, DiffFile, DiffView, FileStatus, Overlap, Pending, none,
    not_found, parse_name_status, parse_numstat,
};
use crate::domains::code::paths::inside;
use crate::domains::git::worktrees::IntegrationMode;
use crate::domains::git::{git, git_ok, git_ok_untrimmed};

impl Code {
    /// One task's own diff (no children): merged, live worktree, branch, or nothing. `whole`: a
    /// task sent back after its merge shows all of its work, not only what its parent lacks.
    pub(super) async fn compute(
        &self,
        repo: &str,
        task_id: &str,
        whole: bool,
    ) -> Result<Computed, CaptainError> {
        let Some(rec) = self.store.query(|c| c.worktree_for_task(task_id))? else {
            return Ok(none(repo, "no worktree yet: the task has not run".into()));
        };
        let merged = match (self.landing(repo, &rec).await?, &rec.merged_sha) {
            (Some(now), _) => Some(now),
            (None, Some(head)) if !self.moved_on(repo, &rec, head).await? => {
                Some(self.merged_files(repo, &rec, head).await?)
            }
            _ => None,
        };
        if let Some((base, head, files, note)) = merged {
            return Ok(Computed {
                view: DiffView::Merged,
                cwd: repo.to_owned(),
                base: Some(base),
                head: Some(head),
                files,
                cut: false,
                note,
            });
        }
        let against = self
            .worktrees
            .compared_with(Path::new(repo), task_id)
            .await?;
        if self.live(Some(&rec)).await {
            let (base, note) = self
                .branch_base(&rec.path, &rec, &against, "HEAD", whole)
                .await?;
            let (files, cut) = self.working_files(&rec.path, &base).await?;
            return Ok(Computed {
                view: DiffView::Worktree,
                cwd: rec.path.clone(),
                base: Some(base),
                head: None,
                files,
                cut,
                note,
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
            let (base, note) = self.branch_base(repo, &rec, &against, &head, whole).await?;
            let files = self.list_files(repo, &[&base, &head], false).await?;
            return Ok(Computed {
                view: DiffView::Branch,
                cwd: repo.to_owned(),
                base: Some(base),
                head: Some(head),
                files,
                cut: false,
                note,
            });
        }
        Ok(none(repo, format!("branch {} is gone", rec.branch)))
    }

    /// §19.3 parent view: the whole branch, files marked by child, unmerged children listed apart.
    #[allow(clippy::too_many_lines)]
    pub(super) async fn tree_diff(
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
            let merged = match (self.landing(repo, own).await?, &own.merged_sha) {
                (Some(now), _) => Some(now),
                // Merged into its own parent: the branch now sits on the parent's, so a
                // fork-point diff is empty. Its merge commit holds the whole subtree's work, as
                // for a merged leaf.
                (None, Some(head)) if !direct && !self.branch_moved_on(repo, own, head).await? => {
                    Some(self.merged_files(repo, own, head).await?)
                }
                _ => None,
            };
            if let Some((base, head, files, note)) = merged {
                whole = Some(Computed {
                    view: DiffView::Tree,
                    cwd: repo.to_owned(),
                    files,
                    base: Some(base),
                    head: Some(head),
                    cut: false,
                    note,
                });
            } else if self
                .worktrees
                .branch_exists(Path::new(repo), &own.branch)
                .await
            {
                let head = self
                    .g(repo, &["rev-parse", &format!("refs/heads/{}", own.branch)])
                    .await?;
                let against = self
                    .worktrees
                    .compared_with(Path::new(repo), task_id)
                    .await?;
                let (base, note) = self.branch_base(repo, own, &against, &head, true).await?;
                whole = Some(Computed {
                    view: DiffView::Tree,
                    cwd: repo.to_owned(),
                    files: self.list_files(repo, &[&base, &head], false).await?,
                    base: Some(base),
                    head: Some(head),
                    cut: false,
                    note,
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
        let mut cut = false;
        // One file's patch needs only the whole branch: the subtasks' own diffs (pending,
        // overlaps, who changed what) cost a full diff each, ~25 git runs per call on a
        // five-subtask tree, and the desktop asks this for every file it fetches ahead.
        let children = if path.is_some() { &[][..] } else { children };
        for child in children {
            let task = self.store.query(|c| c.task_row(&child.task_id))?;
            if let (Some(sha), false) = (&child.merged_sha, direct) {
                let (from, to, _) = self.merged_range(repo, child, sha).await?;
                let mut args: Vec<&str> = DIFF.to_vec();
                args.extend(["--name-only", "-z", &from, &to]);
                let names = self.g(repo, &args).await?;
                for f in names.split('\0').filter(|f| !f.is_empty()) {
                    touch_b(&mut by_file, f, &task.id);
                    touch(&mut merged, f, &task.id);
                }
                if !self.moved_on(repo, child, sha).await? {
                    continue;
                }
            }
            if task.intent == TaskIntent::Cancelled {
                continue;
            }
            let c = self.compute(repo, &task.id, false).await?;
            if c.view == DiffView::None {
                continue;
            }
            for f in &c.files {
                touch_b(&mut by_file, &f.path, &task.id);
            }
            cut |= c.cut;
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
            whole.as_ref().and_then(|w| w.note.clone())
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
            truncated: cut,
            note,
        };
        if let (Some(path), Some(w)) = (path, &whole) {
            (out.patch, out.truncated) = self.patch_of(w, path, max).await?;
        }
        Ok(out)
    }

    /// `git diff --name-status` and `--numstat` of one range, joined by path.
    pub(super) async fn list_files(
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
                    off_index: false,
                }
            })
            .collect())
    }

    pub(super) async fn patch_of(
        &self,
        c: &Computed,
        path: &str,
        max: usize,
    ) -> Result<(Option<String>, bool), CaptainError> {
        // By its name now first: a new file can take the name another one was renamed from.
        let named = |old: bool| {
            c.files.iter().find(|x| {
                let name = if old {
                    x.old_path.as_deref()
                } else {
                    Some(x.path.as_str())
                };
                name == Some(path)
            })
        };
        let Some(f) = named(false).or_else(|| named(true)) else {
            return Err(not_found(format!("{path} is not in this diff")));
        };
        if f.binary {
            return Ok((None, false));
        }
        let text = if f.off_index {
            self.off_index_diff(&c.cwd, c.base.as_deref().unwrap_or("HEAD"), &f.path, &[])
                .await?
        } else if f.status == FileStatus::Untracked {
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
}
