//! Which files the reader takes, and reading them. Markdown is drawn, other text shown as it is. The paths come from agents: only a regular file
//! of a readable size is opened, since a pipe or a device could be read for ever.

use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Longer files are for the editor: the Markdown parser takes four times as long for twice the
/// text, 0.5 to 3 seconds at this size (12/22).
pub const MOST: u64 = 256 * 1024;
/// Text shown as it is needs no such parser, but colours take time too.
const MOST_PLAIN: u64 = 1024 * 1024;
/// How much of a file tells whether it is text.
const START: usize = 8 * 1024;
/// A picture in a file; larger ones are not worth the memory.
const MOST_PICTURE: u64 = 20 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Read {
    Text(String),
    TooLong,
    NotText,
    Missing,
}

/// Changes when the file is written again.
pub type Stamp = (Option<SystemTime>, u64);

/// Whether a file is Markdown by its name.
#[must_use]
pub fn is_markdown(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| ["md", "markdown"].contains(&e.to_ascii_lowercase().as_str()))
}

/// The longest file at `path` the reader shows.
#[must_use]
pub fn most(path: &Path) -> u64 {
    if is_markdown(path) { MOST } else { MOST_PLAIN }
}

/// Whether the reader can show the file, by its size and its first words. Not for the UI thread.
#[must_use]
pub fn is_readable(path: &Path) -> bool {
    let fits = std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.len() <= most(path));
    if !fits {
        return false;
    }
    let mut start = Vec::new();
    let got = std::fs::File::open(path).and_then(|f| {
        let limit = u64::try_from(START).unwrap_or(u64::MAX);
        f.take(limit).read_to_end(&mut start)
    });
    // The last character may be cut in two.
    let text = match std::str::from_utf8(&start) {
        Ok(_) => true,
        Err(e) => start.len() == START && e.error_len().is_none(),
    };
    got.is_ok() && text && !start.contains(&0)
}

#[must_use]
pub fn stamp(path: &Path) -> Option<Stamp> {
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.modified().ok(), meta.len()))
}

/// Reads the file at `path`. Not for the UI thread.
#[must_use]
pub fn read(path: &Path) -> Read {
    let Ok(meta) = std::fs::metadata(path) else {
        return Read::Missing;
    };
    if !meta.is_file() {
        return Read::NotText;
    }
    let most = most(path);
    let mut bytes = Vec::new();
    // One byte more than fits: the file may have grown since.
    let got = std::fs::File::open(path).and_then(|f| f.take(most + 1).read_to_end(&mut bytes));
    match got {
        Err(_) => Read::Missing,
        Ok(n) if n as u64 > most => Read::TooLong,
        Ok(_) => match String::from_utf8(bytes) {
            Ok(text) if !text.contains('\0') => Read::Text(text),
            _ => Read::NotText,
        },
    }
}

/// The file on this Mac a picture's address means, if it is one: a relative one starts in `base`,
/// the folder of the text. Anything on the web is none.
#[must_use]
pub fn picture(address: &str, base: Option<&Path>) -> Option<PathBuf> {
    let address = match address.split_once("://") {
        Some(("file", rest)) => rest,
        Some(_) => return None,
        None => address,
    };
    let path = PathBuf::from(crate::ui::paths::percent_decode(address)?);
    let path = if path.is_absolute() {
        path
    } else {
        base?.join(path)
    };
    let meta = std::fs::metadata(&path).ok()?;
    (meta.is_file() && meta.len() <= MOST_PICTURE).then_some(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_text_file_of_a_readable_size_is_read() {
        let dir = tempfile::tempdir().unwrap();
        let file = |name: &str, bytes: &[u8]| {
            let p = dir.path().join(name);
            std::fs::write(&p, bytes).unwrap();
            read(&p)
        };
        assert_eq!(
            file("a.md", "# 你好".as_bytes()),
            Read::Text("# 你好".into())
        );
        assert_eq!(file("b.md", &[0x89, b'P', 0, 0xff]), Read::NotText);
        let long = vec![b'x'; usize::try_from(MOST).unwrap() + 1];
        assert_eq!(file("c.md", &long), Read::TooLong);
        assert_eq!(read(dir.path()), Read::NotText);
        assert_eq!(read(Path::new("/dev/zero")), Read::NotText);
        assert_eq!(read(&dir.path().join("gone.md")), Read::Missing);
        assert!(is_markdown(Path::new("/a/REPORT.MD")) && !is_markdown(Path::new("/a/md")));
    }

    #[test]
    fn code_may_be_longer_and_bytes_are_not_text() {
        let dir = tempfile::tempdir().unwrap();
        let file = |name: &str, bytes: &[u8]| {
            let p = dir.path().join(name);
            std::fs::write(&p, bytes).unwrap();
            p
        };
        let long = vec![b'x'; usize::try_from(MOST).unwrap() + 1];
        let code = file("a.rs", &long);
        assert!(is_readable(&code) && matches!(read(&code), Read::Text(_)));
        assert!(!is_readable(&file("a.md", &long)));
        assert!(!is_readable(&file("a.png", &[0x89, b'P', 0, 0xff])));
        assert!(!is_readable(dir.path()) && !is_readable(Path::new("/dev/zero")));
        assert!(is_readable(&file("Makefile", b"")));
        // Cut in the middle of a character.
        let cut = format!("{}你好", "x".repeat(START - 1));
        assert!(is_readable(&file("b.txt", cut.as_bytes())));
        assert!(!is_readable(&file("c.txt", b"x\xe4")));
    }

    #[test]
    fn a_picture_is_a_file_here_or_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a b.png");
        std::fs::write(&file, b"x").unwrap();
        let base = Some(dir.path());
        assert_eq!(picture("a%20b.png", base), Some(file.clone()));
        assert_eq!(
            picture(&format!("file://{}", file.display()), None),
            Some(file)
        );
        for no in [
            "https://example.com/a.png",
            "data:image/png;base64,AA",
            "/dev/zero",
            "gone.png",
        ] {
            assert_eq!(picture(no, base), None, "{no}");
        }
        assert_eq!(picture("a%20b.png", None), None);
    }
}
