//! Reading files, listing them and searching their text, as a task sees them.

use std::path::Path;
use std::time::Duration;

use captain_protocol::{CaptainError, ErrorCode};

use super::{
    CODE_DEFAULT_MAX_BYTES, Code, DiffView, PLAIN_SEARCH_BYTES, PLAIN_SEARCH_FILES,
    PLAIN_TREE_LIMIT, ReadOut, ReadParams, Root, SEARCH_TEXT_MAX, SearchItem, SearchOut,
    SearchParams, TREE_BYTES, TREE_LIMIT, TreeOut, TreeParams, not_found, sorted_unique, under,
};
use crate::domains::code::paths::{clean_rel, inside, is_file, looks_binary};
use crate::domains::git::Worktrees;

/// The first of `all`: at most `most` files, and paths of at most `bytes` together. And whether
/// any were left out.
fn fitting(mut all: Vec<String>, most: usize, bytes: usize) -> (Vec<String>, bool) {
    let mut left = bytes;
    let fit = all.iter().take(most).take_while(|f| {
        let room = left.checked_sub(f.len());
        left = room.unwrap_or(0);
        room.is_some()
    });
    let fit = fit.count();
    let cut = fit < all.len();
    all.truncate(fit);
    (all, cut)
}

impl Code {
    /// A task's live worktree, else its branch (or merge commit); without a task, the default
    /// branch.
    pub(super) async fn root(&self, task_ref: Option<&str>) -> Result<Root, CaptainError> {
        if let Some(r) = task_ref
            && let Some(plain) = self.worktrees.plain_path_of(r)?
        {
            let task = self.store.query(|c| c.task_row(r))?;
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
            let default = self.worktrees.local_default_ref(Path::new(&repo)).await;
            let rev = self
                .g(&repo, &["rev-parse", &format!("{default}^{{commit}}")])
                .await?;
            return Ok(Root::Revision {
                cwd: repo,
                rev,
                task_id: None,
            });
        };
        let task = self.store.query(|c| c.task_row(r))?;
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
        // Merged and cleaned up: its merge commit still has the files as it left them.
        let merged = self.compute(&repo, &task.id, true).await?;
        if merged.view == DiffView::Merged
            && let Some(rev) = merged.head
        {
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
            } => Worktrees::list_plain(Path::new(cwd), PLAIN_TREE_LIMIT + 1)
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
        let most = match &r {
            Root::Worktree { plain: true, .. } => PLAIN_TREE_LIMIT,
            _ => TREE_LIMIT,
        };
        let (files, truncated) = fitting(all, most, TREE_BYTES);
        Ok(TreeOut {
            root: r.out(),
            files,
            truncated,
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
                text: crate::domains::text::utf16_prefix(
                    rest.join("\0").trim_end_matches('\r'),
                    SEARCH_TEXT_MAX,
                )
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
                        text: crate::domains::text::utf16_prefix(
                            line.trim_end_matches('\r'),
                            SEARCH_TEXT_MAX,
                        )
                        .to_owned(),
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

#[cfg(test)]
mod tests {
    use super::fitting;

    #[test]
    fn a_long_list_is_cut_by_number_and_by_size() {
        let all = || ["aaa", "bbb", "ccc"].map(String::from).to_vec();
        assert_eq!(fitting(all(), 3, 9), (all(), false));
        assert_eq!(fitting(all(), 2, 9), (all()[..2].to_vec(), true));
        assert_eq!(fitting(all(), 3, 8), (all()[..2].to_vec(), true));
    }
}
