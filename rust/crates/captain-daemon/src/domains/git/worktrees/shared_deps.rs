//! Installed dependencies of finished tasks. Every subtask of a website has its own
//! `node_modules/` until it is archived, half a gigabyte each and nearly the same files (30 of them,
//! 14 GB, on a disk that was almost full, 12/25).
//!
//! They are not deleted, as build output is: a task that is opened again would need them back, and
//! an install by the daemon runs no install scripts, so it is not what the agent had. Instead a file
//! that another finished task of the repository has too becomes a clone of it: the disk holds the
//! content once, and both stay files of their own, to be changed or deleted alone. APFS can do that,
//! and btrfs and xfs; elsewhere nothing happens.

use std::collections::HashMap;
use std::fs::Metadata;
use std::io::{self, ErrorKind, Read};
use std::path::{Path, PathBuf};

use captain_protocol::CaptainError;

use super::Worktrees;

const DEPS: &str = "node_modules";
/// In a `node_modules` that is done. An install that starts afresh takes it away.
const DONE: &str = ".quoll-shared";
/// A clone before it takes the file's place. A cut off one is overwritten by the next.
const NEW: &str = ".quoll-clone";
/// Smaller files take a block at most: more work to compare than the disk gets back.
const MIN_FILE: u64 = 4096;
const CHUNK: usize = 1 << 16;

type Clone = fn(&Path, &Path) -> io::Result<()>;

/// Finished folders to clone from, by repository and place in the worktree, the newest last: it is
/// the most alike.
#[derive(Debug, Default)]
pub(super) struct Shared(HashMap<(String, String), Vec<PathBuf>>);

impl Worktrees {
    /// Shares what the finished worktree at `path` has with those before it.
    pub(super) async fn share_deps(
        &self,
        repo: &str,
        path: &Path,
        before: &mut Shared,
    ) -> Result<(), CaptainError> {
        for rel in self.ignored_dirs(path).await? {
            let dir = path.join(&rel);
            if dir.file_name().is_none_or(|n| n != DEPS) {
                continue;
            }
            let like = before.0.entry((repo.to_owned(), rel)).or_default();
            let into = dir.clone();
            let others = like.iter().rev().filter(|d| **d != dir && d.is_dir());
            let from: Vec<PathBuf> = others.take(2).cloned().collect();
            let clone = |from: &Path, to: &Path| reflink_copy::reflink(from, to);
            let work = move || share(&into, &from, clone);
            let shared = tokio::task::spawn_blocking(work).await;
            match shared.map_err(|e| super::internal(e.to_string()))? {
                Ok(0) => {}
                Ok(freed) => {
                    tracing::info!(path = %dir.display(), mb = freed >> 20, "dependencies of a finished task share their files with another's");
                }
                Err(e) if e.kind() == ErrorKind::Unsupported => {
                    tracing::debug!(path = %dir.display(), error = %e, "this disk shares no files");
                    return Ok(());
                }
                Err(e) => return Err(super::internal(format!("{}: {e}", dir.display()))),
            }
            like.retain(|d| *d != dir && d.is_dir());
            like.push(dir);
        }
        Ok(())
    }
}

/// Makes every file of `dir` that one of `like` has too a clone of that one; how many bytes that
/// frees.
fn share(dir: &Path, like: &[PathBuf], clone: Clone) -> io::Result<u64> {
    if dir.join(DONE).exists() {
        return Ok(0);
    }
    let mut freed = 0;
    let mut dirs = vec![PathBuf::new()];
    while let Some(sub) = dirs.pop() {
        for e in std::fs::read_dir(dir.join(&sub))? {
            let e = e?;
            let (kind, rel) = (e.file_type()?, sub.join(e.file_name()));
            if kind.is_dir() {
                dirs.push(rel);
                continue;
            }
            let was = e.metadata()?;
            if kind.is_file()
                && let Some(from) = twin(&dir.join(&rel), like.iter().map(|l| l.join(&rel)))?
            {
                let new = dir.join(NEW);
                let _ = std::fs::remove_file(&new);
                clone(&from, &new).map_err(|e| io::Error::new(ErrorKind::Unsupported, e))?;
                // An agent that was just started again may be installing.
                let at = dir.join(&rel);
                if was.modified()? == std::fs::symlink_metadata(&at)?.modified()? {
                    std::fs::rename(&new, &at)?;
                    freed += was.len();
                }
            }
        }
    }
    std::fs::write(dir.join(DONE), "")?;
    Ok(freed)
}

/// The first of `others` that is the same file as `file`, in content and in who may run it.
fn twin(file: &Path, others: impl Iterator<Item = PathBuf>) -> io::Result<Option<PathBuf>> {
    let own = std::fs::symlink_metadata(file)?;
    // A linked file is shared already, by pnpm.
    if own.len() < MIN_FILE || is_linked(&own) {
        return Ok(None);
    }
    for o in others {
        let Ok(m) = std::fs::symlink_metadata(&o) else {
            continue;
        };
        let alike = m.is_file() && m.len() == own.len() && m.permissions() == own.permissions();
        if alike && same_content(file, &o, own.len())? {
            return Ok(Some(o));
        }
    }
    Ok(None)
}

fn is_linked(m: &Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    m.nlink() > 1
}

/// Both have `len` bytes.
fn same_content(a: &Path, b: &Path, len: u64) -> io::Result<bool> {
    let (mut a, mut b) = (std::fs::File::open(a)?, std::fs::File::open(b)?);
    let (mut of_a, mut of_b) = (vec![0; CHUNK], vec![0; CHUNK]);
    let mut left = len;
    while left > 0 {
        let n = usize::try_from(left).map_or(CHUNK, |l| l.min(CHUNK));
        a.read_exact(&mut of_a[..n])?;
        b.read_exact(&mut of_b[..n])?;
        if of_a[..n] != of_b[..n] {
            return Ok(false);
        }
        left -= n as u64;
    }
    Ok(true)
}

#[cfg(test)]
#[path = "shared_deps_tests.rs"]
mod tests;
