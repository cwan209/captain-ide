//! Files an agent puts into a page's file field. Chrome reads them, and it may read more than an
//! agent may: it gets copies, taken from the agent's own folder only.

use std::fs::{File, OpenOptions};
use std::io;
use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};

use captain_protocol::{CaptainError, ErrorCode};

use super::err;
use crate::domains::code::paths::inside;

const MAX_BYTES: u64 = 200 * 1024 * 1024;

fn unreadable(path: &Path, e: &io::Error) -> CaptainError {
    err(ErrorCode::NotFound, format!("{}: {e}", path.display()))
}

/// `file` opened, and its real path. With a `root`, only what lies in it once links are followed.
fn open(root: Option<&Path>, file: &str) -> Result<(File, PathBuf), CaptainError> {
    let Some(root) = root else {
        if !Path::new(file).is_absolute() {
            return Err(err(ErrorCode::Validation, "name the file by its full path"));
        }
        let f = File::open(file).map_err(|e| unreadable(Path::new(file), &e))?;
        return Ok((f, PathBuf::from(file)));
    };
    let real = inside(root, file)?;
    let opened = OpenOptions::new()
        .read(true)
        // Not a link, and no waiting for the other end of a pipe.
        .custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK)
        .open(&real)
        .map_err(|e| unreadable(&real, &e))?;
    // A folder on the way may have become a link after the check: what is open must still be what
    // is inside.
    let same =
        |a: &std::fs::Metadata, b: &std::fs::Metadata| (a.dev(), a.ino()) == (b.dev(), b.ino());
    let still =
        std::fs::symlink_metadata(inside(root, file)?).map_err(|e| unreadable(&real, &e))?;
    let now = opened.metadata().map_err(|e| unreadable(&real, &e))?;
    if !same(&now, &still) {
        return Err(err(
            ErrorCode::Conflict,
            format!("{file} changed while it was opened"),
        ));
    }
    Ok((opened, real))
}

/// Copies `files` into `to`, each under its own name; the copies' paths.
pub(super) fn copy(
    root: Option<&Path>,
    files: &[String],
    to: &Path,
) -> Result<Vec<PathBuf>, CaptainError> {
    let mut out = Vec::new();
    for (i, file) in files.iter().enumerate() {
        let (mut from, real) = open(root, file)?;
        let meta = from.metadata().map_err(|e| unreadable(&real, &e))?;
        if !meta.is_file() {
            return Err(err(ErrorCode::Validation, format!("{file} is not a file")));
        }
        if meta.len() > MAX_BYTES {
            return Err(err(
                ErrorCode::Validation,
                format!("{file} is larger than {} MB", MAX_BYTES / 1024 / 1024),
            ));
        }
        // The page sees the name the agent gave, also when that is a link.
        let name = Path::new(file).file_name().unwrap_or(real.as_os_str());
        let copy = to.join(i.to_string()).join(name);
        let mut write = || -> io::Result<()> {
            std::fs::create_dir_all(to.join(i.to_string()))?;
            io::copy(&mut from, &mut File::create(&copy)?)?;
            Ok(())
        };
        write().map_err(|e| err(ErrorCode::Internal, format!("copying {file}: {e}")))?;
        out.push(copy);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_files_of_the_folder_are_taken_wherever_links_lead() {
        let d = tempfile::tempdir().unwrap();
        let (root, to) = (d.path().join("task"), d.path().join("up"));
        std::fs::create_dir_all(root.join("img")).unwrap();
        std::fs::write(root.join("img/a.png"), "a").unwrap();
        std::fs::write(d.path().join("key"), "secret").unwrap();
        let link = |to: &Path, at: &str| std::os::unix::fs::symlink(to, root.join(at)).unwrap();
        link(&d.path().join("key"), "out.png");
        link(d.path(), "up");
        link(&root.join("img/a.png"), "in.png");
        let take = |f: &str| copy(Some(&root), &[f.to_owned()], &to);

        let got = take("img/a.png").unwrap();
        assert_eq!(std::fs::read_to_string(&got[0]).unwrap(), "a");
        assert!(got[0].ends_with("a.png") && got[0].starts_with(&to));
        assert!(take("in.png").unwrap()[0].ends_with("in.png"));
        for bad in [
            "out.png",
            "up/key",
            "../key",
            "img",
            "none.png",
            "/etc/hosts",
        ] {
            assert!(take(bad).is_err(), "{bad}");
        }
        let whole = root.canonicalize().unwrap().join("img/a.png");
        assert!(take(whole.to_str().unwrap()).is_ok(), "a full path inside");
    }
}
