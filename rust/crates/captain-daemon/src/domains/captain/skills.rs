//! How Captain sizes new work, as a skill file the person edits (Luke 12/16: "write it as a skill,
//! do it with a prompt"), not rules in code. The daemon writes this default once and never
//! overwrites it; Captain reads the file each time new work arrives, so an edit applies at once.

use std::path::{Path, PathBuf};

pub const TASK_SIZING_SKILL: &str = include_str!("task_sizing.md");

#[must_use]
pub fn task_sizing_path(home: &Path) -> PathBuf {
    home.join("skills").join("task-sizing").join("SKILL.md")
}

/// Writes the default skill unless the person already has one. The file appears whole or not at
/// all: a tokio file write can still be in flight when `write_all` returns, and Captain's first
/// message read an empty skill right after the file appeared (blackbox, under load, 12/19).
pub async fn ensure_task_sizing_skill(home: &Path) -> PathBuf {
    let path = task_sizing_path(home);
    if tokio::fs::metadata(&path).await.is_ok() {
        return path;
    }
    let target = path.clone();
    let wrote = tokio::task::spawn_blocking(move || write_once(&target, TASK_SIZING_SKILL)).await;
    if let Ok(Err(e)) = wrote {
        tracing::warn!(error = %e, "task-sizing skill not written");
    }
    path
}

/// Writes `text` to `path` unless something is there already: into a temporary file first, then
/// hard-linked into place, which fails rather than replace a skill the person wrote meanwhile.
fn write_once(path: &Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let Some(dir) = path.parent() else {
        return Ok(());
    };
    std::fs::create_dir_all(dir)?;
    let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = dir.join(format!(".SKILL.md.{}.{n}.tmp", std::process::id()));
    let linked = (|| {
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)?;
        f.write_all(text.as_bytes())?;
        f.sync_all()?;
        match std::fs::hard_link(&tmp, path) {
            Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => Err(e),
            _ => Ok(()),
        }
    })();
    let _ = std::fs::remove_file(&tmp);
    linked
}

/// The line in Captain's system prompt that points at the skill.
#[must_use]
pub fn task_sizing_pointer(path: &Path) -> String {
    format!(
        "Before you create tasks for new work, read the skill file {} with the Read tool and follow it. The person edits that file; read it fresh each time.",
        path.display()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn the_default_skill_reads_whole_the_moment_it_exists() {
        for _ in 0..50 {
            let home = tempfile::tempdir().unwrap();
            let p = task_sizing_path(home.path());
            // Readers racing the first write must see nothing or the whole file, never a part.
            let readers: Vec<_> = (0..4)
                .map(|_| {
                    let p = p.clone();
                    tokio::spawn(async move {
                        for _ in 0..200 {
                            if let Ok(t) = tokio::fs::read_to_string(&p).await {
                                return t;
                            }
                            tokio::task::yield_now().await;
                        }
                        TASK_SIZING_SKILL.to_owned()
                    })
                })
                .collect();
            let path = ensure_task_sizing_skill(home.path()).await;
            assert_eq!(std::fs::read_to_string(&path).unwrap(), TASK_SIZING_SKILL);
            for r in readers {
                assert_eq!(r.await.unwrap(), TASK_SIZING_SKILL);
            }
            // Nothing left behind beside it.
            let n = std::fs::read_dir(path.parent().unwrap()).unwrap().count();
            assert_eq!(n, 1);
        }
    }

    #[tokio::test]
    async fn a_skill_the_person_wrote_is_kept() {
        let home = tempfile::tempdir().unwrap();
        let p = task_sizing_path(home.path());
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, "mine").unwrap();
        ensure_task_sizing_skill(home.path()).await;
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "mine");
        assert!(write_once(&p, "default").is_ok());
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "mine");
    }
}
