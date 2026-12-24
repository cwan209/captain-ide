//! What a click on text may open (Luke 12/22: ⌘-click did nothing on the paths and addresses agents
//! print): a web or mail address in the browser, an existing file in the person's editor.
//! Platform-free: this finds the address or path in the text and the file it means;
//! `ui::open_path` opens it.
//!
//! The text comes from agents, so no other scheme opens and nothing is run: a path is only ever an
//! argument to the editor, and only if it names a regular file.

use std::ops::Range;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// `http`, `https` or `mailto`.
    Url(String),
    /// The file it may mean, best guess first: which one exists decides.
    File(Vec<PathRef>),
}

/// A path as written, relative ones included, and the line after it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathRef {
    pub path: String,
    pub line: Option<u32>,
}

/// A file one of a task's artifacts names: by its full path, or by one that starts in the folder
/// the task works in (`docs/report.md`, as `capi artifact add` shows it).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Made {
    pub path: String,
    pub task_id: String,
}

impl Made {
    /// The file an artifact of `kind` names, if it names one. A plan or report is a file or an
    /// address; evidence may also be words ("40 tests passed").
    #[must_use]
    pub fn of(kind: &str, reference: &str, task_id: &str) -> Option<Self> {
        let file = match kind {
            _ if reference.contains("://") => false,
            "plan" | "report" => true,
            _ => reference.starts_with(['/', '~']) || path(reference).is_some(),
        };
        file.then(|| Self {
            path: reference.to_owned(),
            task_id: task_id.to_owned(),
        })
    }
}

const SCHEMES: [&str; 3] = ["http://", "https://", "mailto:"];

/// Only web and mail links open: an agent chooses the URI, and a custom scheme would run
/// whatever the OS maps it to.
#[must_use]
pub fn openable(uri: &str) -> bool {
    let lower = uri.trim().to_ascii_lowercase();
    SCHEMES.iter().any(|p| lower.starts_with(p)) && !uri.chars().any(char::is_control)
}

/// `other.md#part` without the part: it opens the file. `#L12` stays, a line that [`from_uri`] reads.
#[must_use]
pub fn without_part(url: &str) -> &str {
    match url.split_once('#') {
        Some((file, part))
            if !file.is_empty() && !url.contains("://") && !part.starts_with('L') =>
        {
            file
        }
        _ => url,
    }
}

/// A link's destination (OSC 8, Markdown): an address, a `file:` URI or a plain path.
#[must_use]
pub fn from_uri(uri: &str) -> Option<Target> {
    if openable(uri) {
        return Some(Target::Url(uri.trim().to_owned()));
    }
    let path = match uri.split_once("://") {
        // The host is this Mac's name or empty; the file must exist here either way.
        Some((s, rest)) if s.eq_ignore_ascii_case("file") => &rest[rest.find('/')?..],
        Some(_) => return None,
        None => uri,
    };
    // `涨 5%.md` is a name as it stands.
    let path = percent_decode(path).unwrap_or_else(|| path.to_owned());
    if path.is_empty() || path.starts_with('#') || path.chars().any(char::is_control) {
        return None;
    }
    let (path, line) = split_line(&path);
    Some(Target::File(vec![PathRef {
        path: path.to_owned(),
        line,
    }]))
}

/// The address or path around character `i` of `text`, and the characters it covers.
#[must_use]
pub fn at(text: &[char], i: usize) -> Option<(Range<usize>, Target)> {
    url_at(text, i).or_else(|| path_at(text, i))
}

/// The first path in `text` from character `from` on.
#[must_use]
pub fn next_path(text: &[char], from: usize) -> Option<(Range<usize>, PathRef)> {
    let mut i = from;
    while i < text.len() {
        if is_delimiter(text[i]) {
            i += 1;
            continue;
        }
        let run = run_around(text, i, |c| !is_delimiter(c))?;
        i = run.end;
        if run.len() <= MAX_RUN
            && let Some(found) = path_in(text, run)
            && found.0.start >= from
        {
            return Some(found);
        }
    }
    None
}

/// Characters without a delimiter that may still be a path: longer than any real one. What is
/// longer is data somebody pasted.
const MAX_RUN: usize = 4096;

/// The path in a run without delimiters: all of it, or the first ASCII part that is one. Each
/// reading is tried once: trying each character's froze the window on a long run (C23).
fn path_in(text: &[char], run: Range<usize>) -> Option<(Range<usize>, PathRef)> {
    let read = |r: Range<usize>| {
        let r = trimmed(text, r);
        let s: String = text[r.clone()].iter().collect();
        Some((r, path(&s)?))
    };
    read(run.clone()).or_else(|| {
        let mut at = run.start;
        text[run]
            .chunk_by(|a, b| a.is_ascii() == b.is_ascii())
            .find_map(|part| {
                let r = at..at + part.len();
                at = r.end;
                part[0].is_ascii().then(|| read(r))?
            })
    })
}

fn url_at(text: &[char], i: usize) -> Option<(Range<usize>, Target)> {
    let run = run_around(text, i, |c| {
        c.is_ascii_graphic() && !matches!(c, '<' | '>' | '"' | '`' | '{' | '}' | '|' | '\\' | '^')
    })?;
    // ASCII only: bytes and characters count the same.
    let s: String = text[run.clone()].iter().collect();
    let from = SCHEMES
        .iter()
        .filter_map(|p| {
            s[..]
                .match_indices(p)
                .map(|(at, _)| at)
                .filter(|at| run.start + at <= i)
                .last()
        })
        .max()?;
    let url = trim_url(&s[from..]);
    let range = run.start + from..run.start + from + url.len();
    let bare = SCHEMES.contains(&url);
    (range.contains(&i) && !bare).then(|| (range, Target::Url(url.to_owned())))
}

/// Without the sentence's own punctuation: `(see https://a.b/c).`
fn trim_url(mut s: &str) -> &str {
    loop {
        let Some(last) = s.chars().last() else {
            return s;
        };
        let count = |c: char| s.matches(c).count();
        let cut = match last {
            '.' | ',' | ';' | ':' | '!' | '?' | '\'' | '*' => true,
            ')' => count(')') > count('('),
            ']' => count(']') > count('['),
            _ => false,
        };
        if !cut {
            return s;
        }
        s = &s[..s.len() - last.len_utf8()];
    }
}

fn path_at(text: &[char], i: usize) -> Option<(Range<usize>, Target)> {
    let whole = trimmed(text, run_around(text, i, |c| !is_delimiter(c))?);
    // Chinese runs into a path without a space ("看/tmp/a.md就行"), and names files too.
    let ascii = run_around(text, i, |c| !is_delimiter(c) && c.is_ascii())
        .map(|r| trimmed(text, r))
        .filter(|r| *r != whole);
    let mut found: Option<Range<usize>> = None;
    let mut refs = Vec::new();
    for r in std::iter::once(whole).chain(ascii) {
        let s: String = text[r.clone()].iter().collect();
        if r.contains(&i)
            && let Some(p) = path(&s)
        {
            refs.push(p);
            found.get_or_insert(r);
        }
    }
    Some((found?, Target::File(refs)))
}

fn run_around(text: &[char], i: usize, ok: impl Fn(char) -> bool) -> Option<Range<usize>> {
    if !ok(*text.get(i)?) {
        return None;
    }
    let start = text[..i].iter().rposition(|c| !ok(*c)).map_or(0, |p| p + 1);
    let end = text[i..]
        .iter()
        .position(|c| !ok(*c))
        .map_or(text.len(), |p| i + p);
    Some(start..end)
}

/// Without the `@` of a mention and the sentence's own punctuation.
fn trimmed(text: &[char], mut r: Range<usize>) -> Range<usize> {
    if text[r.start] == '@' {
        r.start += 1;
    }
    while r.end > r.start && matches!(text[r.end - 1], '.' | ':' | '!' | '?') {
        r.end -= 1;
    }
    r
}

/// Characters that end a path in running text. Some may be in a file name; a path in prose or in
/// a program's output is far more often next to one than has one.
#[must_use]
pub fn is_delimiter(c: char) -> bool {
    c.is_whitespace()
        || c.is_control()
        || "\"'`()[]{}<>|,;=*?\\…“”‘’".contains(c)
        // CJK punctuation, full-width forms, box drawing and blocks.
        || matches!(c, '\u{3000}'..='\u{303f}' | '\u{ff00}'..='\u{ffef}' | '\u{2500}'..='\u{259f}')
}

/// `s` as a path, if it reads as one: `src/foo.rs:81`, `~/a/REPORT.md`, `foo.rs:81`, `REPORT.md`.
/// `and/or`, `/help`, `self.id` and `Node.js` do not.
#[must_use]
pub fn path(s: &str) -> Option<PathRef> {
    if s.contains("://") || s.chars().any(is_delimiter) {
        return None;
    }
    let (p, line) = split_line(s);
    let name = p.rsplit('/').next()?;
    let ext = name.rsplit_once('.').map_or("", |(_, e)| e);
    let reads_as_file = if p.contains('/') {
        let absolute = p.starts_with('/');
        let deep = !absolute || p[1..].contains('/');
        deep && (is_extension(ext) || PLAIN_NAMES.contains(&name))
    } else {
        // `Node.js` is a product far more often than a file.
        !name.starts_with('.')
            && (EXTENSIONS.contains(&ext) && (line.is_some() || ext != "js")
                || PLAIN_NAMES.contains(&name) && line.is_some())
    };
    reads_as_file.then(|| PathRef {
        path: p.to_owned(),
        line,
    })
}

/// A link's destination that names a file, spaces and all: `报告 v2/周报.md`, `a b.rs:81`.
#[must_use]
pub fn reads_as_file(dest: &str) -> bool {
    let name = split_line(dest).0;
    let ext = name.rsplit_once('.').map_or("", |(_, e)| e);
    !dest.contains("://") && is_extension(ext)
}

fn is_extension(e: &str) -> bool {
    (1..=12).contains(&e.len())
        && e.starts_with(|c: char| c.is_ascii_alphabetic())
        && e.chars().all(|c| c.is_ascii_alphanumeric())
}

/// Files without an extension worth knowing.
const PLAIN_NAMES: &[&str] = &["Dockerfile", "Justfile", "LICENSE", "Makefile", "README"];

/// What a name without a folder must end in to read as a file.
const EXTENSIONS: &[&str] = &[
    "bash", "c", "cc", "cfg", "conf", "cpp", "cs", "css", "csv", "diff", "gif", "go", "h", "hpp",
    "html", "ini", "java", "jpeg", "jpg", "js", "json", "jsonl", "jsx", "kt", "lock", "log", "lua",
    "md", "mjs", "patch", "pdf", "php", "png", "py", "rb", "rs", "scss", "sh", "sql", "svg",
    "swift", "toml", "ts", "tsx", "txt", "vue", "xml", "yaml", "yml", "zsh",
];

/// `a.rs:81`, `a.rs:81:5`, `a.rs:81-90`, `a.rs#L81`, `a.rs#L81-L90`: the path and its first line.
fn split_line(s: &str) -> (&str, Option<u32>) {
    let marks = s.match_indices(':').chain(s.match_indices("#L"));
    for (at, mark) in marks {
        let rest = &s[at + mark.len()..];
        let digits = rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_digit()).len();
        let (n, tail) = rest.split_at(digits);
        let tail_ok = tail.is_empty()
            || tail.starts_with([':', '-'])
                && tail[1..]
                    .trim_start_matches('L')
                    .chars()
                    .all(|c| c.is_ascii_digit());
        if let (true, Ok(n)) = (tail_ok, n.parse()) {
            return (&s[..at], Some(n));
        }
    }
    (s, None)
}

#[must_use]
pub fn percent_decode(s: &str) -> Option<String> {
    let mut out = Vec::with_capacity(s.len());
    let mut bytes = s.bytes();
    while let Some(b) = bytes.next() {
        if b == b'%' {
            let hex = [bytes.next()?, bytes.next()?];
            out.push(u8::from_str_radix(std::str::from_utf8(&hex).ok()?, 16).ok()?);
        } else {
            out.push(b);
        }
    }
    String::from_utf8(out).ok()
}

/// A file to open: the project it is in, if it is in one of the folders looked in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub root: Option<PathBuf>,
    pub file: PathBuf,
    pub line: Option<u32>,
}

/// The first of `refs` that is a regular file; a relative path is looked for in `roots` in order,
/// then in the repositories directly inside them (Captain's workspace holds the person's).
/// Reads the file system: not for the UI thread.
#[must_use]
pub fn resolve(refs: &[PathRef], roots: &[PathBuf], home: Option<&Path>) -> Option<Found> {
    find(refs, roots, home, Path::is_file)
}

/// The first of `refs` that is a folder, looked for in the same places. Finder may show it; opened,
/// an app would start.
#[must_use]
pub fn folder(refs: &[PathRef], roots: &[PathBuf], home: Option<&Path>) -> Option<PathBuf> {
    find(refs, roots, home, Path::is_dir).map(|f| f.file)
}

fn find(
    refs: &[PathRef],
    roots: &[PathBuf],
    home: Option<&Path>,
    is: fn(&Path) -> bool,
) -> Option<Found> {
    let mut all = roots.to_vec();
    for r in roots {
        let mut repos: Vec<PathBuf> = std::fs::read_dir(r)
            .into_iter()
            .flatten()
            .filter_map(|e| Some(e.ok()?.path()))
            .filter(|p| p.join(".git").exists() && !all.contains(p))
            .collect();
        repos.sort();
        all.extend(repos);
    }
    let file = |r: &PathRef| {
        let p = match (r.path.strip_prefix("~/"), home) {
            (Some(rest), Some(h)) => h.join(rest),
            _ => PathBuf::from(&r.path),
        };
        if p.is_absolute() {
            return is(&p).then_some(p);
        }
        all.iter().map(|root| root.join(&p)).find(|p| is(p))
    };
    let (file, line) = refs.iter().find_map(|r| Some((file(r)?, r.line)))?;
    let root = all
        .into_iter()
        .filter(|r| file.starts_with(r))
        .max_by_key(|r| r.components().count());
    Some(Found { root, file, line })
}

#[cfg(test)]
mod tests;
