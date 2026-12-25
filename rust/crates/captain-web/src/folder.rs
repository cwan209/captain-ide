//! The one folder a page may read: web files in it, by path. A link in the folder that leads out of it,
//! a hidden file (`.env`, `.git`) and a file of another kind are not there for the page: it may load
//! from the internet, so what it can read it could also send away.

use std::path::{Component, Path, PathBuf};

/// Larger files are refused: they are read at once, while the window waits.
const MOST: u64 = 64 * 1024 * 1024;

/// A file of the folder, as the page gets it.
#[derive(Debug, PartialEq, Eq)]
pub struct Served {
    pub kind: &'static str,
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone)]
pub struct Folder {
    /// Without links in it.
    root: PathBuf,
}

impl Folder {
    /// The folder of `file`, and the name the page has in it. `root`: a folder above it whose files
    /// belong to the page as well.
    #[must_use]
    pub fn of(file: &Path, root: Option<&Path>) -> Option<(Self, String)> {
        let file = file.canonicalize().ok().filter(|f| f.is_file())?;
        let above = root.and_then(|r| r.canonicalize().ok());
        let root = above
            .filter(|r| file.starts_with(r))
            .or_else(|| file.parent().map(Path::to_owned))?;
        let name = file.strip_prefix(&root).ok()?.to_str()?.to_owned();
        Some((Self { root }, name))
    }

    /// The file at `path` of a page address, already decoded.
    #[must_use]
    pub fn serve(&self, path: &str) -> Option<Served> {
        let path = Path::new(path.trim_start_matches('/'));
        let plain = path.components().all(|c| match c {
            Component::Normal(name) => !name.to_string_lossy().starts_with('.'),
            _ => false,
        });
        if !plain {
            return None;
        }
        let mut file = self.root.join(path);
        if file.is_dir() {
            file.push("index.html");
        }
        let real = file.canonicalize().ok()?;
        let inside = real.strip_prefix(&self.root).ok()?;
        // Where a link leads counts, not what it is called.
        let hidden = |c: Component<'_>| c.as_os_str().to_string_lossy().starts_with('.');
        if inside.components().any(hidden) {
            return None;
        }
        let kind = kind(&real)?;
        let size = real.metadata().ok().filter(std::fs::Metadata::is_file)?;
        if size.len() > MOST {
            return None;
        }
        let bytes = std::fs::read(&real).ok()?;
        Some(Served { kind, bytes })
    }
}

/// Whether the name is a page's.
#[must_use]
pub fn is_page(file: &Path) -> bool {
    kind(file) == Some("text/html")
}

/// The media type by the name's ending; none for what a page has no use for.
fn kind(file: &Path) -> Option<&'static str> {
    let ending = file.extension()?.to_str()?.to_ascii_lowercase();
    Some(match ending.as_str() {
        "html" | "htm" => "text/html",
        "css" => "text/css",
        "js" | "mjs" => "text/javascript",
        "json" | "geojson" | "map" | "webmanifest" => "application/json",
        "csv" => "text/csv",
        "tsv" => "text/tab-separated-values",
        "txt" | "md" => "text/plain",
        "xml" => "text/xml",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "ico" => "image/x-icon",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "wasm" => "application/wasm",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn site() -> (tempfile::TempDir, Folder) {
        let dir = tempfile::tempdir().unwrap();
        let site = dir.path().join("site");
        std::fs::create_dir_all(site.join("data/.cache")).unwrap();
        std::fs::write(dir.path().join("secret.json"), "outside").unwrap();
        std::fs::write(site.join("index.html"), "<p>hi").unwrap();
        std::fs::write(site.join("data/图 1.json"), "{}").unwrap();
        std::fs::write(site.join("data/.cache/a.json"), "hidden").unwrap();
        std::fs::write(site.join(".env"), "KEY=1").unwrap();
        std::fs::write(site.join("id_rsa"), "key").unwrap();
        let (folder, name) = Folder::of(&site.join("index.html"), None).unwrap();
        assert_eq!(name, "index.html");
        (dir, folder)
    }

    #[test]
    fn a_page_reads_its_own_web_files() {
        let (_dir, folder) = site();
        let page = folder.serve("/index.html").unwrap();
        assert_eq!(
            (page.kind, page.bytes.as_slice()),
            ("text/html", &b"<p>hi"[..])
        );
        assert_eq!(
            folder.serve("/data/图 1.json").unwrap().kind,
            "application/json"
        );
        assert_eq!(folder.serve("/").unwrap().kind, "text/html");
        assert_eq!(folder.serve("/gone.css"), None);
    }

    #[test]
    fn nothing_outside_the_folder_nothing_hidden_nothing_else() {
        let (_dir, folder) = site();
        for path in [
            "/../secret.json",
            "/data/../../secret.json",
            "//etc/hosts",
            "/.env",
            "/data/.cache/a.json",
            "/id_rsa",
        ] {
            assert_eq!(folder.serve(path), None, "{path}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_link_out_of_the_folder_leads_nowhere() {
        use std::os::unix::fs::symlink;
        let (dir, folder) = site();
        let site = dir.path().join("site");
        symlink(dir.path().join("secret.json"), site.join("out.json")).unwrap();
        symlink(dir.path(), site.join("up")).unwrap();
        symlink(site.join("data/.cache/a.json"), site.join("shown.json")).unwrap();
        for path in ["/out.json", "/up/secret.json", "/shown.json"] {
            assert_eq!(folder.serve(path), None, "{path}");
        }
    }

    #[test]
    fn a_folder_above_counts_only_when_it_is_above() {
        let (dir, _) = site();
        let file = dir.path().join("site/index.html");
        let (_, name) = Folder::of(&file, Some(dir.path())).unwrap();
        assert_eq!(name, "site/index.html");
        let (_, name) = Folder::of(&file, Some(&dir.path().join("site/data"))).unwrap();
        assert_eq!(name, "index.html");
    }

    #[test]
    fn pages_are_told_by_their_name() {
        assert!(is_page(Path::new("a/Report.HTML")));
        assert!(!is_page(Path::new("a/report.html.md")));
    }
}
