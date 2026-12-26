//! What a tree without a repository made: files in its folder under `Artifacts` (§15.2). A repo
//! tree has its PR; these had only the link in Captain's chat, and the task page and the library
//! said there was nothing (Mac mini 12/22). So each file is recorded as a `report` artifact of the
//! finished main task.

use std::path::{Path, PathBuf};

use captain_core::domains::wiki::{ArtifactAddParams, ArtifactListParams};
use captain_core::{Task, TaskIntent};
use captain_protocol::CaptainError;

use super::Worktrees;
use crate::store::Store;

/// More files than this is a folder to look through, not a list: only the folder is recorded.
const MAX_FILES: usize = 20;
/// Entries looked at before the folder counts as large, however few of them are files.
const MAX_ENTRIES: usize = 2_000;

/// The files under `dir`, sorted, without hidden ones, what tools install and links (a link can
/// lead anywhere). `None` when there are more than [`MAX_FILES`].
fn files(dir: &Path) -> Option<Vec<PathBuf>> {
    let mut out = Vec::new();
    let mut dirs = vec![dir.to_path_buf()];
    let mut seen = 0;
    while let Some(d) = dirs.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            seen += 1;
            let name = e.file_name();
            let name = name.to_string_lossy();
            if name.starts_with('.') || matches!(&*name, "node_modules" | "__pycache__") {
                continue;
            }
            match e.file_type() {
                Ok(t) if t.is_dir() => dirs.push(e.path()),
                Ok(t) if t.is_file() => out.push(e.path()),
                _ => {}
            }
            if out.len() > MAX_FILES || seen > MAX_ENTRIES {
                return None;
            }
        }
    }
    out.sort();
    Some(out)
}

/// Records what finished main task `id` made, once per file; nothing for any other task.
pub fn record(store: &Store, worktrees: &Worktrees, id: &str) -> Result<(), CaptainError> {
    let task: Task = store.query(|c| c.task_row(id))?;
    if task.parent_id.is_some() || !task.no_repo || task.intent != TaskIntent::Done {
        return Ok(());
    }
    // What a task of the tree named itself has its title and its task: once more under the main
    // task, the library showed every such file twice.
    let of_tree = ArtifactListParams {
        root_id: Some(task.id.clone()),
        ..ArtifactListParams::default()
    };
    let named = store.query(|c| c.artifact_list(&of_tree))?;
    for dir in worktrees.tree_dirs(id)? {
        let dir = PathBuf::from(dir);
        let made = files(&dir).unwrap_or_else(|| vec![dir.clone()]);
        for path in made {
            if named.iter().any(|a| dir.join(&a.ref_) == path) {
                continue;
            }
            let name = path.strip_prefix(&dir).ok().filter(|p| *p != Path::new(""));
            let title = name.or_else(|| path.file_name().map(Path::new));
            let p = ArtifactAddParams {
                task_id: task.id.clone(),
                kind: "report".into(),
                ref_: path.to_string_lossy().into_owned(),
                title: title.map(|t| t.to_string_lossy().into_owned()),
                state: None,
            };
            store.command_as("system", |c, ctx| c.artifact_add(ctx, &p))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use serde_json::json;

    use super::*;
    use crate::domains::git::worktrees::WorktreeDeps;
    use crate::testkit::{create, set_intent, store};

    #[test]
    fn a_large_folder_is_not_listed_file_by_file() {
        let dir = tempfile::tempdir().unwrap();
        for i in 0..=MAX_FILES {
            std::fs::write(dir.path().join(format!("{i}.md")), "x").unwrap();
        }
        assert_eq!(files(dir.path()), None);
    }

    #[tokio::test]
    async fn a_finished_task_without_a_repo_lists_its_files_once() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let rt = crate::testkit::runtime_with(&home, &[]);
        let st = store(&rt);
        let wt = Worktrees::new(WorktreeDeps {
            store: Arc::clone(&st),
            workspace: dir.path().join("ws"),
            worktrees_dir: home.join("worktrees"),
            git_env: None,
            on_removed: None,
            integration: None,
        });
        let task = create(&st, json!({"title": "story", "noRepo": true}));
        let place = PathBuf::from(&wt.tree_dirs(&task.id).unwrap()[0]);
        std::fs::create_dir_all(place.join("img")).unwrap();
        for f in ["story.md", "img/cover.png", ".DS_Store"] {
            std::fs::write(place.join(f), "x").unwrap();
        }
        #[cfg(unix)]
        std::os::unix::fs::symlink("/etc/hosts", place.join("link")).unwrap();
        let listed = || {
            let p = ArtifactListParams {
                task_id: Some(task.id.clone()),
                ..ArtifactListParams::default()
            };
            let mut t: Vec<_> = st
                .query(|c| c.artifact_list(&p))
                .unwrap()
                .into_iter()
                .filter_map(|a| a.title)
                .collect();
            t.sort();
            t
        };
        record(&st, &wt, &task.id).unwrap();
        assert!(listed().is_empty(), "not done yet");
        set_intent(&st, &task.id, TaskIntent::Done);
        record(&st, &wt, &task.id).unwrap();
        record(&st, &wt, &task.id).unwrap();
        assert_eq!(listed(), ["img/cover.png", "story.md"]);

        // Its agent named one itself, from its folder, as agents do.
        std::fs::write(place.join("map.md"), "x").unwrap();
        let own = ArtifactAddParams {
            task_id: task.id.clone(),
            kind: "report".into(),
            ref_: "map.md".into(),
            title: Some("the map".into()),
            state: None,
        };
        st.command_as("system", |c, ctx| c.artifact_add(ctx, &own))
            .unwrap();
        record(&st, &wt, &task.id).unwrap();
        assert_eq!(listed(), ["img/cover.png", "story.md", "the map"]);
    }
}
