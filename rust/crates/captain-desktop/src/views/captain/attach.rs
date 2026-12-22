//! Images the person sends with a message to Captain. Each is copied under the Captain home and
//! rides in the message as `![name](/absolute/path)`: the chat shows it, Captain opens it with its
//! Read tool, and a task's brief can carry the same path to a worker.

use std::fs::{DirBuilder, File, OpenOptions};
use std::io::{Read as _, Write as _};
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::tf;

/// Far above any screenshot; a file this big was picked by mistake.
const MAX_BYTES: u64 = 30 * 1024 * 1024;

/// File extensions worth trying to paste as an image; what the file is, its bytes decide.
const EXTENSIONS: [&str; 10] = [
    "png", "jpg", "jpeg", "gif", "webp", "heic", "heif", "tif", "tiff", "bmp",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Saved {
    pub name: String,
    pub path: PathBuf,
}

#[derive(Debug, Clone)]
pub enum Source {
    File(PathBuf),
    /// From the clipboard, which has no name for it.
    Bytes(Vec<u8>),
}

#[must_use]
pub fn dir(captain_home: &Path) -> PathBuf {
    captain_home.join("captain").join("images")
}

#[must_use]
pub fn looks_like_image(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
}

/// Copies an image into `dir`. A copy, because a screenshot dragged from its floating thumbnail
/// is a temporary file that is gone a moment later.
///
/// # Errors
/// What to tell the person: not an image, too big, or the copy failed.
pub fn save(dir: &Path, source: Source) -> Result<Saved, String> {
    let (name, bytes) = match source {
        Source::Bytes(b) => ("image".to_owned(), b),
        Source::File(p) => {
            let name = p
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let bytes = read(&p).map_err(|e| failed(&name, &e))?;
            (name, bytes)
        }
    };
    if bytes.len() as u64 > MAX_BYTES {
        return Err(tf!(
            "{} 超过 30 MB，没有加上",
            "{} is over 30 MB and was not added",
            name
        ));
    }
    let Some((ext, readable)) = kind(&bytes) else {
        return Err(tf!(
            "{} 不是图片，没有加上",
            "{} is not an image and was not added",
            name
        ));
    };
    write(dir, ext, readable, &bytes)
        .map(|path| Saved {
            name: alt(&name),
            path,
        })
        .map_err(|e| failed(&name, &e))
}

fn failed(name: &str, e: &std::io::Error) -> String {
    tf!(
        "没能加上 {}：{}",
        "Could not add {}: {}",
        name,
        e.to_string()
    )
}

fn read(p: &Path) -> std::io::Result<Vec<u8>> {
    let mut out = Vec::new();
    // One byte past the limit is enough to know it is too big.
    File::open(p)?.take(MAX_BYTES + 1).read_to_end(&mut out)?;
    Ok(out)
}

/// The image's extension, and whether Claude reads that format as it is.
fn kind(b: &[u8]) -> Option<(&'static str, bool)> {
    let brand = b.get(4..12).unwrap_or_default();
    Some(match b {
        _ if b.starts_with(b"\x89PNG\r\n\x1a\n") => ("png", true),
        _ if b.starts_with(b"\xff\xd8\xff") => ("jpg", true),
        _ if b.starts_with(b"GIF8") => ("gif", true),
        _ if b.starts_with(b"RIFF") && b.get(8..12) == Some(b"WEBP") => ("webp", true),
        _ if b.starts_with(b"II*\0") || b.starts_with(b"MM\0*") => ("tiff", false),
        _ if b.starts_with(b"BM") => ("bmp", false),
        _ if brand.starts_with(b"ftyp")
            && [&b"heic"[..], b"heix", b"hevc", b"mif1", b"msf1"].contains(&&brand[4..]) =>
        {
            ("heic", false)
        }
        _ => return None,
    })
}

fn write(dir: &Path, ext: &str, readable: bool, bytes: &[u8]) -> std::io::Result<PathBuf> {
    static SEQ: AtomicU32 = AtomicU32::new(0);
    DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    let ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    let stem = format!("{ms}-{}", SEQ.fetch_add(1, Ordering::Relaxed));
    let path = dir.join(format!("{stem}.{ext}"));
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)?
        .write_all(bytes)?;
    if readable {
        return Ok(path);
    }
    let png = dir.join(format!("{stem}.png"));
    let done = to_png(&path, &png);
    let _ = std::fs::remove_file(&path);
    done.map(|()| png)
}

/// iPhone photos (HEIC) and TIFF, which Claude cannot open, through macOS's own converter.
fn to_png(from: &Path, to: &Path) -> std::io::Result<()> {
    let ok = Command::new("/usr/bin/sips")
        .args(["-s", "format", "png"])
        .arg(from)
        .arg("--out")
        .arg(to)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()?
        .code()
        == Some(0);
    if ok && to.is_file() {
        Ok(())
    } else {
        Err(std::io::Error::other("sips"))
    }
}

/// A file name as Markdown image text: nothing in it may end the brackets or the line.
fn alt(name: &str) -> String {
    name.chars()
        .map(|c| match c {
            '[' | ']' | '\\' | '`' | '<' | '>' | '!' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect()
}

/// The message as sent: the words, then the images, one per line.
#[must_use]
pub fn message(text: &str, images: &[Saved]) -> String {
    let lines: Vec<String> = images
        .iter()
        .map(|i| format!("![{}]({})", i.name, i.path.display()))
        .collect();
    match (text.is_empty(), lines.is_empty()) {
        (_, true) => text.to_owned(),
        (true, false) => lines.join("\n"),
        (false, false) => format!("{text}\n\n{}", lines.join("\n")),
    }
}

/// The reverse of [`message`], for a message that comes back to the input box.
#[must_use]
pub fn split(message: &str, dir: &Path) -> (String, Vec<Saved>) {
    let mut text = message.trim_end();
    let mut images = Vec::new();
    loop {
        let (rest, last) = text.rsplit_once('\n').unwrap_or(("", text));
        let Some(image) = one(last, dir) else { break };
        images.push(image);
        text = rest.trim_end();
    }
    images.reverse();
    (text.to_owned(), images)
}

fn one(line: &str, dir: &Path) -> Option<Saved> {
    let (name, path) = line
        .strip_prefix("![")?
        .strip_suffix(')')?
        .split_once("](")?;
    let path = PathBuf::from(path);
    (path.parent() == Some(dir)).then(|| Saved {
        name: name.to_owned(),
        path,
    })
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt as _;

    use super::*;

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\nrest";

    #[test]
    fn an_image_is_copied_where_only_the_person_reads_it() {
        let tmp = tempfile::tempdir().unwrap();
        let from = tmp.path().join("shot [1].png");
        std::fs::write(&from, PNG).unwrap();
        let to = dir(tmp.path());
        let a = save(&to, Source::File(from.clone())).unwrap();
        let b = save(&to, Source::File(from)).unwrap();
        assert_ne!(a.path, b.path);
        assert_eq!(a.name, "shot _1_.png");
        assert_eq!(std::fs::read(&a.path).unwrap(), PNG);
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!((mode(&to), mode(&a.path)), (0o700, 0o600));
    }

    #[test]
    fn what_a_file_is_its_bytes_say() {
        let tmp = tempfile::tempdir().unwrap();
        let fake = tmp.path().join("notes.png");
        std::fs::write(&fake, "hello").unwrap();
        let to = dir(tmp.path());
        assert!(
            save(&to, Source::File(fake))
                .unwrap_err()
                .contains("notes.png")
        );
        assert!(save(&to, Source::File(tmp.path().join("gone.png"))).is_err());
        assert!(!to.exists());
        let jpg = save(&to, Source::Bytes(b"\xff\xd8\xff\xe0".to_vec())).unwrap();
        assert_eq!(jpg.path.extension().unwrap(), "jpg");
        assert_eq!(kind(b"\0\0\0\x18ftypheic"), Some(("heic", false)));
        assert_eq!(kind(b"\0\0\0\x18ftypisom"), None);
        assert_eq!(kind(b""), None);
    }

    #[test]
    fn a_message_comes_apart_as_it_was_put_together() {
        let d = Path::new("/h/captain/images");
        let image = |n: &str| Saved {
            name: n.into(),
            path: d.join(n),
        };
        let both = [image("a.png"), image("b (2).png")];
        for (text, images) in [
            ("看这个\n第二行", &both[..]),
            ("", &both[..]),
            ("只有字", &[]),
        ] {
            let m = message(text, images);
            assert_eq!(split(&m, d), (text.to_owned(), images.to_vec()));
        }
        assert_eq!(
            message("hi", &both[..1]),
            "hi\n\n![a.png](/h/captain/images/a.png)"
        );
        // An image the person typed from elsewhere is their words.
        let typed = "![x](/tmp/x.png)";
        assert_eq!(split(typed, d), (typed.to_owned(), Vec::new()));
    }

    #[test]
    fn extensions_decide_what_a_paste_tries() {
        assert!(looks_like_image(Path::new("/a/IMG_1.HEIC")));
        assert!(!looks_like_image(Path::new("/a/b.pdf")));
        assert!(!looks_like_image(Path::new("/a/png")));
    }
}
