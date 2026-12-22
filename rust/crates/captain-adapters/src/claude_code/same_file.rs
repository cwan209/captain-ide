//! Whether two paths lead to the same place, asked of the file system. macOS has several spellings
//! of one path that resolving it leaves as they are (`/System/Volumes/Data/…`), so a comparison of
//! resolved text misses them.

use std::fs::Metadata;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};

/// A file's or folder's identity: device and inode.
type Id = (u64, u64);

fn id(m: &Metadata) -> Id {
    (m.dev(), m.ino())
}

/// Whether existing resolved path `p` is `place`, or is below it. `true` when it cannot be told.
pub(super) fn is_in(p: &Path, place: &Path) -> bool {
    if p.starts_with(place) {
        return true;
    }
    let Ok(place) = place.metadata() else {
        return false;
    };
    chain(p).is_none_or(|ids| ids.contains(&id(&place)))
}

/// The identity of `p` and of every folder above it. The way up is `..`, which the file system
/// answers, not the text of the path. `None` when that is not possible.
fn chain(p: &Path) -> Option<Vec<Id>> {
    // Files named by number have no folder above them in the path.
    if p.starts_with("/.vol") {
        return None;
    }
    let meta = p.metadata().ok()?;
    let mut ids = vec![id(&meta)];
    let mut dir = if meta.is_dir() {
        p.to_path_buf()
    } else {
        p.parent()?.to_path_buf()
    };
    // Deeper than any path the system opens.
    for _ in 0..1024 {
        let here = id(&dir.metadata().ok()?);
        ids.push(here);
        dir.push("..");
        if id(&dir.metadata().ok()?) == here {
            return Some(ids);
        }
    }
    None
}

/// Whether `p` is a second name (a hard link) of a file below one of `dirs`. Only a file with more
/// than one name is looked up.
pub(super) fn is_other_name_below(p: &Path, mut dirs: Vec<PathBuf>) -> bool {
    let Ok(meta) = p.metadata() else { return false };
    if !meta.is_file() || meta.nlink() < 2 {
        return false;
    }
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            // Not followed, so a link to a folder above cannot make this walk endless.
            let Ok(m) = entry.metadata() else { continue };
            if m.is_dir() {
                dirs.push(entry.path());
            } else if id(&m) == id(&meta) {
                return true;
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn another_spelling_is_the_same_place() {
        let root = std::env::temp_dir().join(format!("captain-same-{}", std::process::id()));
        for d in ["home/runs/r", "home/worktrees/t"] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        let home = root.join("home");
        for f in ["user.key", "runs/r/mcp.json", "worktrees/t/a.rs"] {
            std::fs::write(home.join(f), "x").unwrap();
        }
        // Not resolved, so its text says nothing about where it leads.
        let other = home.join("worktrees/t/../../../home");
        let (runs, key) = (root.join("home/runs"), root.join("home/user.key"));
        assert!(is_in(&other.join("runs/r/mcp.json"), &runs));
        assert!(is_in(&other.join("user.key"), &key));
        for p in ["worktrees/t/a.rs", "worktrees/t", "."] {
            assert!(!is_in(&other.join(p), &runs), "{p}");
            assert!(!is_in(&other.join(p), &key), "{p}");
        }
        assert!(!is_in(&other.join("user.key"), &root.join("missing")));
        assert!(is_in(Path::new("/.vol/1/2"), &key));
        std::fs::remove_dir_all(&root).unwrap();
    }
}
