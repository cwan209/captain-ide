//! A task's commits, and the state a verifier must not change.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use captain_core::WorktreeRecord;
use captain_core::domains::worktrees::{CommitsChangedParams, CommitsParams};
use captain_protocol::CaptainError;

use super::pin::refs;
use super::{TaskPlace, Worktrees};

impl Worktrees {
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
        let added = self
            .store()
            .command_as("system", |c, ctx| c.task_commits_scanned(ctx, &p))?
            .added;
        if added != 0 {
            let p = CommitsChangedParams {
                task_id: task_id.to_owned(),
                added,
            };
            self.store()
                .command_as("system", |c, ctx| c.task_commits_changed(ctx, &p))?;
        }
        Ok(added)
    }

    pub(super) async fn live_record(
        &self,
        task_id: &str,
    ) -> Result<Option<WorktreeRecord>, CaptainError> {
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
}

pub(super) fn is_sha(s: &str) -> bool {
    (40..=64).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Untracked files nobody wrote by hand: interpreter and tool caches that any test run recreates.
/// Only ever applied to untracked files; a tracked file under such a name is still a change.
#[must_use]
pub fn is_build_junk(path: &str) -> bool {
    const DIRS: &[&str] = &[
        "__pycache__",
        ".pytest_cache",
        ".mypy_cache",
        ".ruff_cache",
        ".hypothesis",
        ".tox",
        ".nox",
        "node_modules",
    ];
    let parts: Vec<&str> = path
        .trim_matches('"')
        .split('/')
        .filter(|p| !p.is_empty())
        .collect();
    let Some((file, dirs)) = parts.split_last() else {
        return false;
    };
    dirs.iter().any(|d| DIRS.contains(d))
        || *file == ".DS_Store"
        || Path::new(file)
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("pyc") || e.eq_ignore_ascii_case("pyo"))
}

/// The path of a porcelain v1 line, or `None` for a rename or a quoted (unusual) path.
pub(super) fn status_path(line: &str) -> Option<&str> {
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
pub(super) fn plain_files(dir: &Path, limit: usize) -> Vec<String> {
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
