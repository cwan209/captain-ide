//! The text of an output that is a file on this Mac, so it can be read without leaving the app.
//! The path came from an agent: only a plain text file of a readable size is opened.

use std::fmt::Write as _;
use std::io::Read as _;
use std::path::{Path, PathBuf};

use crate::views::reader::file::picture;
use crate::views::reader::text::prepare;
use crate::views::task::files::is_picture;

/// Longer files are for the editor.
pub const MOST: u64 = 256 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Preview {
    /// As Markdown, ready to be shown: the file itself, or its text in a code block. And the folder
    /// the file is in.
    Text(String, Option<PathBuf>),
    /// Only on the branch of a task whose worktree is gone: its text as above, none for a picture.
    OnBranch(Option<(String, Option<PathBuf>)>),
    /// There, but not to be shown here: a folder, a picture, something long.
    Elsewhere,
    Missing,
}

/// Reads the file at `path`. Call it off the main thread.
#[must_use]
pub fn read(path: &Path) -> Preview {
    let Ok(meta) = std::fs::metadata(path) else {
        return Preview::Missing;
    };
    if let Some(picture) = readable_picture(path) {
        return Preview::Text(picture, None);
    }
    // A pipe or a device could be read for ever.
    if !meta.is_file() || meta.len() > MOST {
        return Preview::Elsewhere;
    }
    let mut bytes = Vec::new();
    let read = std::fs::File::open(path).and_then(|f| f.take(MOST).read_to_end(&mut bytes));
    if read.is_err() {
        return Preview::Elsewhere;
    }
    match String::from_utf8(bytes) {
        Ok(text) if !text.contains('\0') => {
            Preview::Text(as_markdown(path, &text), path.parent().map(Path::to_owned))
        }
        _ => Preview::Elsewhere,
    }
}

/// Markdown that shows the picture at `path`, when it is one the app can draw.
fn readable_picture(path: &Path) -> Option<String> {
    let name = path.to_str().filter(|p| is_picture(p))?;
    let url = file_url(name);
    picture(&url, None).is_some().then(|| format!("![]({url})"))
}

/// `path` as an address in Markdown, where a space or a bracket would end it.
fn file_url(path: &str) -> String {
    let plain = |b: &u8| b.is_ascii_alphanumeric() || b"/._-".contains(b);
    path.bytes().fold("file://".to_owned(), |mut url, b| {
        if plain(&b) {
            url.push(char::from(b));
        } else {
            let _ = write!(url, "%{b:02X}");
        }
        url
    })
}

pub(super) fn as_markdown(path: &Path, text: &str) -> String {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
    if matches!(ext.to_ascii_lowercase().as_str(), "md" | "markdown") {
        return prepare(text).text;
    }
    // A fence longer than any in the text, or the block would end there.
    let ticks = text.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    let fence = "`".repeat(ticks.max(2) + 1);
    format!("{fence}{ext}\n{}\n{fence}", text.trim_end())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_is_shown_and_the_rest_is_left_to_its_own_app() {
        let dir = tempfile::tempdir().unwrap();
        let file = |name: &str, bytes: &[u8]| {
            let p = dir.path().join(name);
            std::fs::write(&p, bytes).unwrap();
            read(&p)
        };
        let text = |md: &str| Preview::Text(md.into(), Some(dir.path().to_owned()));
        assert_eq!(file("a.md", b"# Hi"), text("# Hi"));
        assert_eq!(
            file("run.log", b"a\n```\nb\n"),
            text("````log\na\n```\nb\n````")
        );
        assert_eq!(file("p.bin", &[0x89, b'P', 0, 0xff]), Preview::Elsewhere);
        let folder = dir.path().to_str().unwrap();
        let shown = Preview::Text(
            format!("![](file://{folder}/%E5%9B%BE%20%281%29.png)"),
            None,
        );
        assert_eq!(file("图 (1).png", &[0x89, b'P', 0, 0xff]), shown);
        let long = vec![b'x'; usize::try_from(MOST).unwrap() + 1];
        assert_eq!(file("long.txt", &long), Preview::Elsewhere);
        assert_eq!(read(dir.path()), Preview::Elsewhere);
        assert_eq!(read(&dir.path().join("gone.md")), Preview::Missing);
    }
}
