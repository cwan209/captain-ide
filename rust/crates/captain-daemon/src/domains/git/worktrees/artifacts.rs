//! Where a tree without a repository works (§15.2, Luke 12/19, #252): `<workspace>/Artifacts/<title>-<id
//! tail>`. The work is the person's, so it lands where they look, and deleting the task leaves it.

use std::path::{Path, PathBuf};

use captain_core::Task;

use super::{Worktrees, exists};

/// The workspace folder trees without a repository work in.
pub const ARTIFACTS: &str = "Artifacts";

/// The end of a task id, unique enough among one person's trees and stable across renames.
pub(super) fn id_tail(id: &str) -> &str {
    id.get(id.len().saturating_sub(8)..).unwrap_or(id)
}

/// A title as a folder name: no path separators or characters other systems refuse, at most 40
/// characters.
fn folder_name(title: &str) -> String {
    let cleaned: String = title
        .chars()
        .map(|c| {
            if c.is_control() || "/\\:*?\"<>|".contains(c) || c.is_whitespace() {
                '-'
            } else {
                c
            }
        })
        .take(40)
        .collect();
    let trimmed = cleaned.trim_matches(|c| c == '-' || c == '.');
    if trimmed.is_empty() {
        "task".to_owned()
    } else {
        trimmed.to_owned()
    }
}

impl Worktrees {
    /// Where trees without a repository put their files.
    #[must_use]
    pub fn artifacts_dir(&self) -> PathBuf {
        self.d.workspace.join(ARTIFACTS)
    }

    /// A tree's plain directory: the old place under the worktrees directory when it is there,
    /// else the folder in Artifacts whose name ends with the root's id tail (named after its title
    /// when first made, so a rename does not move it), else a new name.
    pub(super) fn plain_dir(&self, root: &Task) -> String {
        let legacy = self.path_for(&root.id);
        if exists(Path::new(&legacy)) {
            return legacy;
        }
        let dir = self.artifacts_dir();
        let tail = format!("-{}", id_tail(&root.id));
        let found = std::fs::read_dir(&dir).ok().and_then(|rd| {
            rd.filter_map(Result::ok)
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .find(|n| n.ends_with(&tail))
        });
        let name = found.unwrap_or_else(|| format!("{}{tail}", folder_name(&root.title)));
        dir.join(name).to_string_lossy().into_owned()
    }

    /// The plain directory is the person's (in Artifacts), not Captain's: deleting the task
    /// leaves it.
    #[must_use]
    pub fn is_persons(&self, path: &Path) -> bool {
        path.parent() == Some(self.artifacts_dir().as_path())
    }
}
