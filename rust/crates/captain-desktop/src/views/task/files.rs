//! The files a task made, whether or not its agent registered them as artifacts (Luke 12/23: a
//! finished HTML report was hard to find). A task without a repository: everything in its folder
//! (`code.tree`). One in a repository: the documents it added (`code.diff`); its code is on the code
//! tab. The folder comes from `code.dir`; when each was written is read from the disk, since the app
//! runs on the machine the agents work on. Platform-free.

use std::collections::HashSet;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Deserialize;
use serde_json::{Value, json};

use super::links::{Artifact, parse};
use super::menu::calls::Call;
use crate::store::model::ago;

/// This many show before 还有 N 个.
pub const SHOWN: usize = 3;
/// Reading more than this from the disk would not help anyone find one.
const MAX_READ: usize = 2000;

/// Folders of pages that tests read; nobody made them to be looked at.
const TEST_DIRS: [&str; 6] = [
    "test",
    "tests",
    "__tests__",
    "fixtures",
    "__fixtures__",
    "testdata",
];

/// Of a folder full of web pages, only the best few are looked into.
const MAX_PAGES: usize = 20;
/// An app's page is short; a report with all its data in it is not, and its start tells enough.
const HEAD: u64 = 256 * 1024;

/// Folders tools fill by themselves.
const TOOL_DIRS: [&str; 5] = ["node_modules", "__pycache__", "target", "venv", "dist-info"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct File {
    /// From the task's folder.
    pub path: String,
    /// Seconds since 1970 it was last written.
    pub at: i64,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Tree {
    files: Vec<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Diff {
    files: Vec<Changed>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Changed {
    path: String,
    status: String,
}

/// Which files changed; the patch itself is not needed, so next to nothing of it is asked for.
#[must_use]
pub fn diff_call(task: &str) -> Call {
    Call::new("code.diff", json!({ "taskId": task, "maxBytes": 1 }), "")
}

#[must_use]
pub fn tree_call(task: &str) -> Call {
    Call::new("code.tree", json!({ "taskId": task }), "")
}

#[must_use]
pub fn dir_call(task: &str) -> Call {
    Call::new("code.dir", json!({ "taskId": task }), "")
}

/// `code.tree`'s files without hidden ones and what tools leave behind.
#[must_use]
pub fn names(tree: &Value) -> Vec<String> {
    let tree: Tree = serde_json::from_value(tree.clone()).unwrap_or_default();
    kept(tree.files)
}

/// The documents `code.diff` says a task added, committed or not.
#[must_use]
pub fn documents(diff: &Value) -> Vec<String> {
    let diff: Diff = serde_json::from_value(diff.clone()).unwrap_or_default();
    let added = |f: &Changed| matches!(f.status.as_str(), "added" | "untracked");
    let files = diff.files.into_iter().filter(added);
    kept(files.map(|f| f.path).filter(|p| rank(p) <= NOTES).collect())
}

/// Folders a repository keeps the pictures of its own product in.
const ASSET_DIRS: [&str; 7] = [
    "public",
    "assets",
    "static",
    "images",
    "img",
    "icons",
    "resources",
];

/// The pictures `code.diff` says a task added to show its work, not to ship them.
#[must_use]
pub fn pictures(diff: &Value) -> Vec<String> {
    let diff: Diff = serde_json::from_value(diff.clone()).unwrap_or_default();
    let added = |f: &Changed| matches!(f.status.as_str(), "added" | "untracked");
    let own = |p: &String| p.split('/').any(|part| ASSET_DIRS.contains(&part));
    let files = diff.files.into_iter().filter(added).map(|f| f.path);
    kept(files.filter(|p| is_picture(p) && !own(p)).collect())
}

/// One the app can draw small.
#[must_use]
pub fn is_picture(path: &str) -> bool {
    matches!(
        extension(path).as_str(),
        "png" | "jpg" | "jpeg" | "gif" | "webp"
    )
}

fn kept(mut files: Vec<String>) -> Vec<String> {
    files.retain(|f| {
        !f.split('/')
            .any(|part| part.starts_with('.') || TOOL_DIRS.contains(&part))
    });
    // By name, a report written in Chinese is the last of thousands.
    files.sort_by_key(|f| rank(f));
    files.truncate(MAX_READ);
    files
}

/// Which of `names` other tasks of the tree said are theirs (`artifact.list`). Without a repository
/// the whole tree works in one folder, and a subtask showed its sibling's page as its own result.
/// `other` says whether a task is one of those; what the subtask named too stays its own.
#[must_use]
pub fn of_others(listed: &Value, dir: &Path, other: impl Fn(&str) -> bool) -> HashSet<PathBuf> {
    let all: Vec<Artifact> = parse(listed);
    let inside = |a: &Artifact| {
        let path = Path::new(&a.target);
        path.strip_prefix(dir).unwrap_or(path).to_owned()
    };
    let (theirs, own): (Vec<_>, Vec<_>) = all.iter().partition(|a| other(&a.task_id));
    let own: HashSet<PathBuf> = own.into_iter().map(inside).collect();
    let theirs = theirs.into_iter().map(inside);
    theirs.filter(|p| !own.contains(p)).collect()
}

/// Reads when each was written, best first. `since`: only files written after it, for a folder that
/// is the person's own and held files before the task.
#[must_use]
pub fn read(dir: &Path, names: Vec<String>, since: Option<i64>) -> Vec<File> {
    let mut files: Vec<File> = names
        .into_iter()
        .filter_map(|path| {
            let meta = std::fs::metadata(dir.join(&path)).ok()?;
            let written = meta.modified().ok()?;
            // A copy keeps the old file's time: when it came to be here counts too.
            let at = meta.created().map_or(written, |c| c.max(written));
            let at = seconds(at);
            (meta.is_file() && since.is_none_or(|s| at >= s)).then_some(File { path, at })
        })
        .collect();
    files.sort_by(|a, b| (rank(&a.path), -a.at, &a.path).cmp(&(rank(&b.path), -b.at, &b.path)));
    files
}

/// The page to show as the task's result: the best web page that needs nothing built first, or the
/// first page of the site it is part of.
#[must_use]
pub fn page(dir: &Path, files: &[File]) -> Option<PathBuf> {
    let web = |f: &&File| matches!(extension(&f.path).as_str(), "html" | "htm");
    let for_tests = |f: &&File| f.path.split('/').any(|part| TEST_DIRS.contains(&part));
    let pages = files.iter().filter(|f| web(f) && !for_tests(f));
    let pages: Vec<&Path> = pages.map(|f| Path::new(&f.path)).collect();
    let shows = |path: &&Path| stands_alone(&dir.join(path));
    let best = *pages.iter().take(MAX_PAGES).find(|p| shows(p))?;
    let first = best.ancestors().skip(1).find_map(|folder| {
        let index = folder.join("index.html");
        pages.iter().find(|p| ***p == *index).filter(|p| shows(p))
    });
    Some(dir.join(first.unwrap_or(&best)))
}

/// Whether a browser can show the file as it is. The page of an app names sources that only its
/// build turns into something a browser runs, and would stay blank. A template of Django, Jinja, PHP
/// or Angular is not a page yet: it would show its marks.
fn stands_alone(path: &Path) -> bool {
    let mut text = Vec::new();
    let read = std::fs::File::open(path).and_then(|f| f.take(HEAD).read_to_end(&mut text));
    let as_written = String::from_utf8_lossy(&text);
    let text = as_written.to_ascii_lowercase();
    let mut sources = text.split("src=").skip(1).filter_map(|rest| {
        let rest = rest.trim_start_matches(['"', '\'']);
        rest.split(['"', '\'', '>', ' ', '?']).next()
    });
    let built = |s: &str| {
        [".ts", ".tsx", ".jsx", ".vue", ".svelte"]
            .iter()
            .any(|e| s.ends_with(e))
    };
    read.is_ok()
        && !text.trim().is_empty()
        && !sources.any(built)
        && !is_template(&text)
        && path
            .parent()
            .is_some_and(|folder| has_its_files(folder, &as_written))
}

/// Whether the styles and scripts the page takes from its own site are there and run as they are. Its
/// folder is all it can read: `/static/style.css` of a server, or a file above it, leaves it bare.
fn has_its_files(folder: &Path, text: &str) -> bool {
    let low = text.to_ascii_lowercase();
    let tags = |name: &'static str| {
        low.match_indices(name).map(|(at, _)| {
            let end = low[at..].find('>').map_or(text.len(), |n| at + n);
            &text[at..end]
        })
    };
    let own = |url: &str| {
        let url = url.split(['?', '#']).next().unwrap_or_default();
        (!url.is_empty() && !url.starts_with("//") && !url.contains(':')).then(|| url.to_owned())
    };
    let there = |url: &str| {
        let inside = url.trim_start_matches('/').trim_start_matches("./");
        let file = folder.join(inside.replace("%20", " "));
        (!inside.split('/').any(|part| part == "..") && file.is_file()).then_some(file)
    };
    let mut styles = tags("<link")
        .filter(|t| attribute(t, "rel").is_some_and(|r| r.eq_ignore_ascii_case("stylesheet")))
        .filter_map(|t| own(attribute(t, "href")?));
    let mut scripts = tags("<script").filter_map(|t| {
        let module = attribute(t, "type").is_some_and(|k| k.eq_ignore_ascii_case("module"));
        Some((own(attribute(t, "src")?)?, module))
    });
    styles.all(|url| there(&url).is_some())
        && scripts
            .all(|(url, module)| there(&url).is_some_and(|file| !module || !is_to_be_built(&file)))
}

/// The value of `name` in a tag, with or without quotes.
fn attribute<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let low = tag.to_ascii_lowercase();
    let at = low.match_indices(name).find_map(|(at, _)| {
        let apart = low[..at].ends_with(|c: char| c.is_ascii_whitespace());
        let after = at + name.len();
        (apart && low[after..].starts_with('=')).then_some(after + 1)
    })?;
    let value = &tag[at..];
    let quote = value.chars().next().filter(|c| "\"'".contains(*c));
    match quote {
        Some(q) => value[1..].split(q).next(),
        None => value.split([' ', '\n', '\t', '/', '>']).next(),
    }
}

/// Whether a module takes in what only a build can give it: a package by its name, styles, a view.
fn is_to_be_built(module: &Path) -> bool {
    let mut text = Vec::new();
    let read = std::fs::File::open(module).and_then(|f| f.take(HEAD).read_to_end(&mut text));
    let text = String::from_utf8_lossy(&text);
    let from = |line: &str| {
        let line = line.trim();
        // `import x from 'a'`, `import 'a'`, and the last line of a long one: `} from 'a'`.
        let rest = line.strip_prefix("import").or(line.strip_prefix('}'))?;
        let named = rest
            .rsplit_once(" from ")
            .map_or(rest, |(_, from)| from)
            .trim();
        let quote = named.chars().next().filter(|c| "\"'".contains(*c))?;
        named[1..].split(quote).next().map(str::to_owned)
    };
    let taken_in = |name: String| {
        let file = [".", "/", "http:", "https:"]
            .iter()
            .any(|s| name.starts_with(s));
        let ends = [
            ".css", ".scss", ".vue", ".svelte", ".jsx", ".tsx", ".ts", ".svg",
        ];
        !file || ends.iter().any(|e| name.ends_with(e))
    };
    // With a map of names the page finds packages by itself; rare enough to show the pictures then.
    read.is_err() || text.lines().filter_map(from).any(taken_in)
}

/// Whether `text`, in lower case, has marks that a server or a build fills in. Scripts are left out:
/// they have braces of their own, and a page with one may fill in `{{ }}` by itself.
fn is_template(text: &str) -> bool {
    let mut words = String::new();
    let mut rest = text;
    let mut scripts = false;
    while let Some((before, after)) = rest.split_once("<script") {
        words.push_str(before);
        scripts = true;
        rest = after.split_once("</script").map_or("", |(_, after)| after);
    }
    words.push_str(rest);
    let any = |marks: &[&str]| marks.iter().any(|m| words.contains(m));
    any(&[
        "{%",
        "<%",
        "<?php",
        "<?=",
        " *ngif=",
        " *ngfor=",
        "[(ngmodel)]",
    ]) || (!scripts && any(&["{{"]))
}

fn seconds(t: SystemTime) -> i64 {
    t.duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|d| i64::try_from(d.as_secs()).ok())
        .unwrap_or_default()
}

/// [`rank`] of Markdown.
const NOTES: u8 = 1;

/// What a person opens to read comes before notes, then pictures and data, then scripts and logs.
fn rank(path: &str) -> u8 {
    match extension(path).as_str() {
        "html" | "htm" | "pdf" | "docx" | "pptx" | "xlsx" => 0,
        "md" => NOTES,
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "csv" | "txt" => 2,
        _ => 3,
    }
}

fn extension(path: &str) -> String {
    Path::new(path)
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default()
}

impl File {
    /// `REPORT.html`, and the folder it is in, if any.
    #[must_use]
    pub fn name(&self) -> (&str, Option<&str>) {
        match self.path.rsplit_once('/') {
            Some((dir, name)) => (name, Some(dir)),
            None => (&self.path, None),
        }
    }

    /// `3 分钟前 · data/raw`.
    #[must_use]
    pub fn note(&self, now: i64) -> String {
        let when = ago(now - self.at);
        match self.name().1 {
            Some(dir) => format!("{when} · {dir}"),
            None => when,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(files: &[File]) -> Vec<&str> {
        files.iter().map(|f| f.path.as_str()).collect()
    }

    #[test]
    fn hidden_files_and_tool_folders_are_left_out() {
        let tree = json!({"files": [".DS_Store", ".venv/x.py", "REPORT.html", "a/b.csv",
            "node_modules/x/index.js", "src/__pycache__/m.pyc"]});
        assert_eq!(names(&tree), ["REPORT.html", "a/b.csv"]);
        assert!(names(&json!({})).is_empty());
        let mut many: Vec<_> = (0..MAX_READ).map(|i| format!("many/{i}.txt")).collect();
        many.push("报告/周报.md".into());
        let names = names(&json!({ "files": many }));
        assert_eq!((names.len(), names[0].as_str()), (MAX_READ, "报告/周报.md"));
    }

    #[test]
    fn in_a_repository_only_the_documents_a_task_added_count() {
        let f = |path: &str, status: &str| json!({"path": path, "status": status, "tasks": []});
        let diff = json!({"files": [f("REPORT.md", "added"), f("README.md", "modified"),
            f("src/lib.rs", "added"), f("out/page.html", "untracked"), f("old.md", "deleted")]});
        assert_eq!(documents(&diff), ["out/page.html", "REPORT.md"]);
    }

    #[test]
    fn pictures_of_the_work_are_not_those_of_the_product() {
        let f = |path: &str, status: &str| json!({"path": path, "status": status, "tasks": []});
        let diff = json!({"files": [f("docs/Home.PNG", "added"), f("public/logo.png", "added"),
            f("shots/a.jpg", "modified"), f("REPORT.md", "added"), f("app/icon.svg", "added")]});
        assert_eq!(pictures(&diff), ["docs/Home.PNG"]);
    }

    #[test]
    fn what_another_task_named_is_not_this_ones() {
        let a = |task: &str, target: &str| json!({"id": "af", "taskId": task, "ref": target});
        let listed = json!({"items": [a("t_b", "site/index.html"), a("t_b", "/w/plan.csv"),
            a("t_a", "report.md"), a("t_b", "both.md"), a("t_a", "/w/both.md")]});
        let of = of_others(&listed, Path::new("/w"), |t| t == "t_b");
        let mut of: Vec<_> = of.iter().map(|p| p.display().to_string()).collect();
        of.sort();
        assert_eq!(of, ["plan.csv", "site/index.html"]);
        assert!(of_others(&json!({}), Path::new("/w"), |_| true).is_empty());
    }

    #[test]
    fn what_a_person_reads_comes_first_then_the_newest() {
        let dir = tempfile::tempdir().unwrap();
        let old = SystemTime::now() - std::time::Duration::from_secs(3600);
        for name in ["a.py", "data.csv", "old.md", "REPORT.html"] {
            std::fs::write(dir.path().join(name), "x").unwrap();
        }
        let all = |since| {
            let names = ["a.py", "data.csv", "old.md", "REPORT.html", "gone.md"];
            read(dir.path(), names.map(str::to_owned).to_vec(), since)
        };
        assert_eq!(
            paths(&all(None)),
            ["REPORT.html", "old.md", "data.csv", "a.py"]
        );
        // Files that were in the person's folder before the task are not its work.
        assert_eq!(all(Some(seconds(old))).len(), 4);
        let later = seconds(SystemTime::now()) + 60;
        assert!(all(Some(later)).is_empty());
    }

    #[test]
    fn the_page_shown_is_one_a_browser_can_show_as_it_is() {
        let dir = tempfile::tempdir().unwrap();
        let mut files = Vec::new();
        for (name, text) in [
            ("notes.md", "x"),
            ("empty.html", " "),
            (
                "index.html",
                r#"<div id="root"></div><script type="module" src="/src/main.tsx">"#,
            ),
            (
                "report.HTML",
                r#"<h1>Disk</h1><script src="https://cdn.example/chart.js">"#,
            ),
        ] {
            std::fs::write(dir.path().join(name), text).unwrap();
            files.push(File {
                path: name.into(),
                at: 0,
            });
        }
        let page = page(dir.path(), &files);
        assert_eq!(page, Some(dir.path().join("report.HTML")));
        assert_eq!(super::page(dir.path(), &files[..3]), None);
    }

    #[test]
    fn a_template_or_a_page_of_the_tests_is_no_result() {
        for text in [
            r#"{% extends "base.html" %}{% block body %}<h1>Orders</h1>{% endblock %}"#,
            "<ul><li>{{ order.name }}</li></ul>",
            r#"<li *ngFor="let o of orders">{{ o.name }}</li>"#,
            "<h1><?php echo $title ?></h1><script src=\"a.js\"></script>",
        ] {
            assert!(is_template(&text.to_ascii_lowercase()), "{text}");
        }
        for text in [
            r#"<div id="app">{{ total }}</div><script src="vue.js"></script>"#,
            "<h1>Disk</h1><script>const a = {b:{{}}, c: '{% x %}'}</script><p>80% {used}</p>",
        ] {
            assert!(!is_template(text), "{text}");
        }
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("tests")).unwrap();
        std::fs::write(dir.path().join("tests/login.html"), "<form>").unwrap();
        assert_eq!(page(dir.path(), &made(&["tests/login.html"])), None);
    }

    #[test]
    fn a_page_that_needs_its_server_or_a_build_is_not_shown() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        for (name, text) in [
            ("style.css", "a{}"),
            (
                "App.js",
                "import { a } from './src/a.js';\nimport 'https://x.example/b.js';",
            ),
            (
                "src/main.js",
                "import { createApp } from 'vue'\nimport App from './App.vue'",
            ),
            ("src/long.js", "import {\n  ref,\n} from 'vue'"),
            ("src/plain.js", "import './style.css'"),
        ] {
            std::fs::write(dir.path().join(name), text).unwrap();
        }
        let shows = |head: &str| {
            std::fs::write(dir.path().join("index.html"), format!("{head}<h1>x</h1>")).unwrap();
            page(dir.path(), &made(&["index.html"])).is_some()
        };
        for head in [
            r#"<link rel="stylesheet" href="/style.css?v=2"><script src=App.js></script>"#,
            r#"<link href="./style.css" rel=stylesheet><script type="module" src="/App.js"></script>"#,
            r#"<link rel="stylesheet" href="https://a.example/b.css"><link rel="icon" href="/no.ico">"#,
            r#"<script src="//cdn.example/a.js"></script><script>let a = 1</script>"#,
        ] {
            assert!(shows(head), "{head}");
        }
        for head in [
            r#"<link rel="stylesheet" href="/static/style.css">"#,
            r#"<link rel="stylesheet" href="../style.css">"#,
            r#"<script src="/socket.io/socket.io.js"></script>"#,
            r#"<script type="module" src="/src/main.js"></script>"#,
            r#"<script type="module" src="/src/plain.js"></script>"#,
            r#"<script type="module" src="/src/long.js"></script>"#,
        ] {
            assert!(!shows(head), "{head}");
        }
    }

    #[test]
    fn a_site_shows_its_first_page() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("site/about")).unwrap();
        let names = ["site/about/me.html", "site/prices.html", "site/index.html"];
        for name in names {
            std::fs::write(dir.path().join(name), "<h1>x</h1>").unwrap();
        }
        let shown = |names: &[&str]| page(dir.path(), &made(names)).unwrap();
        assert_eq!(shown(&names), dir.path().join(names[2]));
        assert_eq!(shown(&names[1..]), dir.path().join(names[2]));
        // A page added to a site that was there is what the task made.
        assert_eq!(shown(&names[..2]), dir.path().join(names[0]));
    }

    fn made(names: &[&str]) -> Vec<File> {
        let file = |name: &&str| File {
            path: (*name).into(),
            at: 0,
        };
        names.iter().map(file).collect()
    }

    #[test]
    fn a_file_says_when_and_where() {
        let f = File {
            path: "data/raw/t.csv".into(),
            at: 1000,
        };
        assert_eq!(f.name(), ("t.csv", Some("data/raw")));
        assert_eq!(f.note(1180), "3 分钟前 · data/raw");
    }
}
