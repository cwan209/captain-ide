//! Which files the reader takes, and reading them. The paths come from agents: only a regular file
//! of a readable size is opened, since a pipe or a device could be read for ever.

use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Longer files are for the editor: the Markdown parser takes four times as long for twice the
/// text, 0.5 to 3 seconds at this size (12/22).
pub const MOST: u64 = 256 * 1024;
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
    let mut bytes = Vec::new();
    // One byte more than fits: the file may have grown since.
    let got = std::fs::File::open(path).and_then(|f| f.take(MOST + 1).read_to_end(&mut bytes));
    match got {
        Err(_) => Read::Missing,
        Ok(n) if n as u64 > MOST => Read::TooLong,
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
