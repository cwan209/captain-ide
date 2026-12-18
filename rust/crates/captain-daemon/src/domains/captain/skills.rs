//! How Captain sizes new work, as a skill file the person edits (Luke 12/16: "write it as a skill,
//! do it with a prompt"), not rules in code. The daemon writes this default once and never
//! overwrites it; Captain reads the file each time new work arrives, so an edit applies at once.

use std::path::{Path, PathBuf};

pub const TASK_SIZING_SKILL: &str = include_str!("task_sizing.md");

#[must_use]
pub fn task_sizing_path(home: &Path) -> PathBuf {
    home.join("skills").join("task-sizing").join("SKILL.md")
}

/// Writes the default skill unless the person already has one.
pub async fn ensure_task_sizing_skill(home: &Path) -> PathBuf {
    let path = task_sizing_path(home);
    if tokio::fs::metadata(&path).await.is_err() {
        if let Some(dir) = path.parent() {
            let _ = tokio::fs::create_dir_all(dir).await;
        }
        // create_new: a skill the person wrote meanwhile is never overwritten.
        if let Ok(mut f) = tokio::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .await
        {
            use tokio::io::AsyncWriteExt;
            let _ = f.write_all(TASK_SIZING_SKILL.as_bytes()).await;
        }
    }
    path
}

/// The line in Captain's system prompt that points at the skill.
#[must_use]
pub fn task_sizing_pointer(path: &Path) -> String {
    format!(
        "Before you create tasks for new work, read the skill file {} with the Read tool and follow it. The person edits that file; read it fresh each time.",
        path.display()
    )
}
