//! The file browser's tree: `code.tree` gives flat paths; the browser shows folders first, sorted,
//! and only the open folders' children.

use std::collections::{BTreeMap, HashSet};

#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct Dir {
    dirs: BTreeMap<String, Dir>,
    files: Vec<String>,
}

/// One visible row of the browser.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreeRow {
    pub depth: usize,
    /// Of a folder with nothing but one folder in it: both, as `a/b`.
    pub name: String,
    /// The full path: what `code.read` and the open/closed set use.
    pub path: String,
    pub is_dir: bool,
    pub open: bool,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct FileTree {
    root: Dir,
}

/// Case-insensitive, so `README.md` sits among the r's, then exact, so the order is total.
fn key(s: &str) -> (String, String) {
    (s.to_lowercase(), s.to_owned())
}

impl FileTree {
    #[must_use]
    pub fn from_paths<S: AsRef<str>>(paths: &[S]) -> Self {
        let mut root = Dir::default();
        for p in paths {
            let mut parts: Vec<&str> = p.as_ref().split('/').filter(|s| !s.is_empty()).collect();
            let Some(file) = parts.pop() else {
                continue;
            };
            let mut dir = &mut root;
            for d in parts {
                dir = dir.dirs.entry(d.to_owned()).or_default();
            }
            dir.files.push(file.to_owned());
        }
        sort(&mut root);
        Self { root }
    }

    /// The visible rows when the folders in `open` are expanded.
    #[must_use]
    pub fn rows(&self, open: &HashSet<String>) -> Vec<TreeRow> {
        self.rows_where(&|dir| open.contains(dir))
    }

    /// The visible rows when `open` says which folders are expanded.
    #[must_use]
    pub fn rows_where(&self, open: &dyn Fn(&str) -> bool) -> Vec<TreeRow> {
        let mut out = Vec::new();
        walk(&self.root, "", 0, open, &mut out);
        out
    }

    /// Every folder on the way to `path`, so revealing a file opens its parents.
    #[must_use]
    pub fn parents(path: &str) -> Vec<String> {
        let parts: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
        (1..parts.len()).map(|n| parts[..n].join("/")).collect()
    }
}

fn sort(d: &mut Dir) {
    d.files.sort_by_key(|f| key(f));
    d.files.dedup();
    for child in d.dirs.values_mut() {
        sort(child);
    }
}

fn walk(d: &Dir, prefix: &str, depth: usize, open: &dyn Fn(&str) -> bool, out: &mut Vec<TreeRow>) {
    let join = |name: &str| {
        if prefix.is_empty() {
            name.to_owned()
        } else {
            format!("{prefix}/{name}")
        }
    };
    let mut dirs: Vec<(&String, &Dir)> = d.dirs.iter().collect();
    dirs.sort_by_key(|(n, _)| key(n));
    for (name, mut child) in dirs {
        let mut name = name.clone();
        // One row for `src/main/java/com/…`: a level each leaves no room for the files' names.
        while let (true, 1, Some((only, next))) = (
            child.files.is_empty(),
            child.dirs.len(),
            child.dirs.iter().next(),
        ) {
            name = format!("{name}/{only}");
            child = next;
        }
        let path = join(&name);
        let is_open = open(&path);
        out.push(TreeRow {
            depth,
            name,
            path: path.clone(),
            is_dir: true,
            open: is_open,
        });
        if is_open {
            walk(child, &path, depth + 1, open, out);
        }
    }
    for f in &d.files {
        out.push(TreeRow {
            depth,
            name: f.clone(),
            path: join(f),
            is_dir: false,
            open: false,
        });
    }
}

/// The highlighter's language for a path, by extension or well-known name. `None` = plain text.
#[must_use]
pub fn language(path: &str) -> Option<&'static str> {
    let name = path.rsplit('/').next().unwrap_or(path);
    // `Dockerfile.dev` and `Containerfile` are as common as the plain name.
    if ["Dockerfile", "Containerfile"]
        .iter()
        .any(|n| name == *n || name.strip_prefix(n).is_some_and(|r| r.starts_with('.')))
    {
        return Some("dockerfile");
    }
    if name == "Makefile" || name == "GNUmakefile" {
        return Some("make");
    }
    let ext = name.rsplit_once('.')?.1.to_ascii_lowercase();
    Some(match ext.as_str() {
        "rs" => "rust",
        "ts" | "mts" | "cts" => "typescript",
        "tsx" => "tsx",
        "js" | "mjs" | "cjs" | "jsx" => "javascript",
        "py" | "pyi" => "python",
        "go" => "go",
        "tf" | "tfvars" | "tofu" | "hcl" => "hcl",
        "dockerfile" => "dockerfile",
        "proto" => "proto",
        "graphql" | "gql" => "graphql",
        "xml" | "xsd" | "xsl" | "svg" | "plist" | "csproj" => "xml",
        "json" | "jsonc" | "tfstate" | "ipynb" => "json",
        "toml" => "toml",
        "yaml" | "yml" => "yaml",
        "md" | "markdown" | "mdx" => "markdown",
        "sh" | "bash" | "zsh" => "bash",
        "html" | "htm" => "html",
        "css" | "scss" => "css",
        "sql" => "sql",
        "c" | "h" => "c",
        "cc" | "cpp" | "cxx" | "hpp" | "hxx" => "cpp",
        "java" => "java",
        "kt" | "kts" => "kotlin",
        "lua" => "lua",
        "rb" => "ruby",
        "swift" => "swift",
        _ => return None,
    })
}
