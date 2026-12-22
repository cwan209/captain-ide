//! The files a live worktree changed: what git compares, and what it does not track.

use std::path::Path;

use captain_protocol::{CaptainError, ErrorCode};

use super::super::paths::{inside, looks_binary};
use super::{CODE_DEFAULT_MAX_BYTES, Code, DiffFile, FileStatus, parse_numstat};
use crate::domains::git::git_ok_untrimmed;

const UNTRACKED_LIMIT: usize = 2_000;

impl Code {
    /// Every file that differs from `base`, and whether some were left out.
    pub(super) async fn working_files(
        &self,
        cwd: &str,
        base: &str,
    ) -> Result<(Vec<DiffFile>, bool), CaptainError> {
        let mut files = self.list_files(cwd, &[base], true).await?;
        let (untracked, cut) = self.untracked(cwd).await?;
        for u in untracked {
            // `git rm --cached`, or an index rebuilt without the file: git lists it twice, as
            // deleted and as new. To a reader it is one file, compared as it is on disk.
            let gone = |f: &DiffFile| f.path == u.path && f.status == FileStatus::Deleted;
            let Some(i) = files.iter().position(gone) else {
                files.push(u);
                continue;
            };
            let nums = self
                .off_index_diff(cwd, base, &u.path, &["--numstat", "-z"])
                .await?;
            if nums.is_empty() {
                files.remove(i);
                continue;
            }
            let (additions, deletions, binary) =
                parse_numstat(&nums).remove(&u.path).unwrap_or_default();
            files[i] = DiffFile {
                status: FileStatus::Modified,
                additions: (!binary).then_some(additions),
                deletions: (!binary).then_some(deletions),
                binary,
                off_index: true,
                ..u
            };
        }
        Ok((files, cut))
    }

    /// `git diff` of a file that is on disk but not in the index, against its content in `base`.
    pub(super) async fn off_index_diff(
        &self,
        cwd: &str,
        base: &str,
        path: &str,
        format: &[&str],
    ) -> Result<String, CaptainError> {
        inside(Path::new(cwd), path)?;
        let safe = self.no_filters(cwd).await;
        let blob = format!("{base}:{path}");
        let mut args: Vec<&str> = safe.iter().map(String::as_str).collect();
        args.push("--literal-pathspecs");
        args.extend(super::DIFF);
        args.extend_from_slice(format);
        args.extend([blob.as_str(), "--", path]);
        git_ok_untrimmed(Path::new(cwd), &args, &self.opts(cwd, None))
            .await
            .map_err(|e| CaptainError::new(ErrorCode::Internal, e.to_string()))
    }

    /// Untracked files of a live worktree, counted as all-new lines.
    async fn untracked(&self, cwd: &str) -> Result<(Vec<DiffFile>, bool), CaptainError> {
        let out = self
            .g(cwd, &["ls-files", "-z", "--others", "--exclude-standard"])
            .await?;
        let mut files = Vec::new();
        let mut paths = out.split('\0').filter(|p| !p.is_empty());
        for path in paths.by_ref().take(UNTRACKED_LIMIT) {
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
                off_index: false,
            });
        }
        Ok((files, paths.next().is_some()))
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use serde_json::json;

    use crate::testkit::{Harness, commit_file, create, sh_git};

    #[tokio::test]
    async fn a_file_out_of_the_index_is_one_change_and_a_reused_name_shows_the_new_file() {
        let h = Harness::new(true).await;
        let id = create(&h.store, json!({"title": "a"})).id;
        let w = h.domains.worktrees.ensure(&id).await.unwrap();
        let cwd = Path::new(&w.path);
        let long = "a line\n".repeat(30);
        commit_file(cwd, "kept.txt", "a\nb\n");
        commit_file(cwd, "same.txt", "s\n");
        commit_file(cwd, "moved.txt", &long);
        let base = sh_git(cwd, &["rev-parse", "HEAD"]);
        // The branch starts after these files.
        sh_git(
            Path::new(&w.path),
            &["update-ref", "refs/heads/main", &base],
        );
        sh_git(cwd, &["rm", "-q", "--cached", "kept.txt", "same.txt"]);
        std::fs::write(cwd.join("kept.txt"), "a\nc\n").unwrap();
        sh_git(cwd, &["mv", "moved.txt", "now.txt"]);
        std::fs::write(cwd.join("moved.txt"), "a new one\n").unwrap();

        let d = h.ok("code.diff", json!({"taskId": id})).await;
        let files: Vec<(&str, &str)> = d["files"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| (f["path"].as_str().unwrap(), f["status"].as_str().unwrap()))
            .collect();
        assert_eq!(
            files,
            [
                ("kept.txt", "modified"),
                ("now.txt", "renamed"),
                ("moved.txt", "untracked")
            ],
            "{d}"
        );
        assert_eq!(
            (&d["files"][0]["additions"], &d["files"][0]["deletions"]),
            (&json!(1), &json!(1))
        );
        let patch = async |path: &str| {
            let d = h.ok("code.diff", json!({"taskId": id, "path": path})).await;
            d["patch"].as_str().unwrap().to_owned()
        };
        let kept = patch("kept.txt").await;
        assert!(
            kept.contains("-b\n+c\n") && kept.contains("+++ b/kept.txt"),
            "{kept}"
        );
        assert!(patch("moved.txt").await.contains("+a new one"));
    }

    #[tokio::test]
    async fn a_list_cut_short_says_so() {
        let h = Harness::new(true).await;
        let id = create(&h.store, json!({"title": "a"})).id;
        let w = h.domains.worktrees.ensure(&id).await.unwrap();
        for i in 0..super::UNTRACKED_LIMIT {
            std::fs::write(Path::new(&w.path).join(format!("f{i:05}")), "x").unwrap();
        }
        let d = h.ok("code.diff", json!({"taskId": id})).await;
        assert_eq!(d["truncated"], false);
        std::fs::write(Path::new(&w.path).join("g"), "x").unwrap();
        let d = h.ok("code.diff", json!({"taskId": id})).await;
        assert_eq!(d["truncated"], true);
        assert_eq!(d["files"].as_array().unwrap().len(), super::UNTRACKED_LIMIT);
    }
}
