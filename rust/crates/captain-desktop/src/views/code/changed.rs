//! The changed files as a tree (Luke 12/24): full paths repeated the same folders on every line.
//! The folders start open, since the list is there to show what changed. No GPUI here.

use std::collections::HashMap;

use super::model::{FileStatus, Row};
use super::tree::FileTree;

/// One line of the list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Line {
    Dir {
        depth: usize,
        /// Of a folder with nothing but one folder in it: both, as `a/b`.
        name: String,
        path: String,
        open: bool,
        /// How many changed files are somewhere in it.
        files: usize,
    },
    File {
        depth: usize,
        name: String,
        path: String,
        label: String,
        old: Option<String>,
        status: FileStatus,
        counts: String,
        overlap: bool,
    },
    Pending {
        task_id: String,
        title: String,
        files: usize,
    },
}

/// The files under their folders, those in the `open` ones, then the subtasks not merged yet.
#[must_use]
pub fn lines(rows: Vec<Row>, open: &dyn Fn(&str) -> bool) -> Vec<Line> {
    let mut files = HashMap::new();
    let mut inside: HashMap<String, usize> = HashMap::new();
    let mut pending = Vec::new();
    for row in rows {
        match row {
            Row::File { ref path, .. } => {
                for dir in FileTree::parents(path) {
                    *inside.entry(dir).or_default() += 1;
                }
                files.insert(path.clone(), row);
            }
            Row::Pending {
                task_id,
                title,
                files,
            } => pending.push(Line::Pending {
                task_id,
                title,
                files,
            }),
        }
    }
    let paths: Vec<&String> = files.keys().collect();
    let tree = FileTree::from_paths(&paths).rows_where(open);
    let mut out = Vec::with_capacity(tree.len() + pending.len());
    for r in tree {
        if r.is_dir {
            out.push(Line::Dir {
                files: inside.get(&r.path).copied().unwrap_or(0),
                depth: r.depth,
                name: r.name,
                path: r.path,
                open: r.open,
            });
        } else if let Some(Row::File {
            path,
            label,
            old,
            status,
            counts,
            overlap,
            ..
        }) = files.remove(&r.path)
        {
            out.push(Line::File {
                depth: r.depth,
                name: r.name,
                path,
                label,
                old,
                status,
                counts,
                overlap,
            });
        }
    }
    out.extend(pending);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(path: &str) -> Row {
        Row::File {
            task_id: "t".into(),
            path: path.into(),
            label: path.into(),
            old: None,
            status: FileStatus::Modified,
            counts: "+1 −0".into(),
            overlap: false,
        }
    }

    fn drawn(rows: &[Row], shut: &[&str]) -> Vec<String> {
        lines(rows.to_vec(), &|dir| !shut.contains(&dir))
            .into_iter()
            .map(|l| match l {
                Line::Dir {
                    depth, name, files, ..
                } => format!("{}{name}/ {files}", "  ".repeat(depth)),
                Line::File { depth, name, .. } => format!("{}{name}", "  ".repeat(depth)),
                Line::Pending { title, .. } => format!("({title})"),
            })
            .collect()
    }

    #[test]
    fn files_stand_under_their_folders_and_subtasks_last() {
        let mut rows = vec![
            file("README.md"),
            file("lib/store/disk/cache.rs"),
            file("lib/store/disk/cache_test.rs"),
            file("lib/sync/sync.rs"),
            file("lib/sync/fake/fake.rs"),
        ];
        rows.push(Row::Pending {
            task_id: "t2".into(),
            title: "later".into(),
            files: 1,
        });
        assert_eq!(
            drawn(&rows, &[]),
            [
                "lib/ 4",
                "  store/disk/ 2",
                "    cache.rs",
                "    cache_test.rs",
                "  sync/ 2",
                "    fake/ 1",
                "      fake.rs",
                "    sync.rs",
                "README.md",
                "(later)",
            ]
        );
        assert_eq!(
            drawn(&rows, &["lib/store/disk", "lib/sync"]),
            [
                "lib/ 4",
                "  store/disk/ 2",
                "  sync/ 2",
                "README.md",
                "(later)"
            ]
        );
    }

    /// A file deleted to make room for a folder of the same name.
    #[test]
    fn a_file_and_a_folder_may_share_a_name() {
        assert_eq!(drawn(&[file("a"), file("a/b")], &[]), ["a/ 1", "  b", "a"]);
    }
}
