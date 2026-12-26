//! `git worktree add`, and what is left when it does not finish (exploratory G16 and D2, 12/22):
//! a directory with half the files and a registration git keeps `locked`, or a whole worktree no
//! row knows of. The next start then refused the directory as somebody else's, for good. A note on
//! disk says which directories Captain is making; until it is taken away no agent has run there,
//! so everything in them is Captain's to remove.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use captain_protocol::{CaptainError, ErrorCode};

use super::cleanup::remove_all;
use super::forget::forget_gone;
use super::pin::pin_repo;
use super::{Worktrees, branch_target, clear_stale_dir, internal, lock_for, mkdir_private};
use crate::domains::git::cmd::{GitError, GitOptions, GitPin, git_ok};
use crate::domains::git::land::git_in;
use crate::domains::git::leftover;

impl Worktrees {
    /// Where notes about git commands under way are kept.
    pub(in crate::domains::git) fn in_progress_dir(&self) -> PathBuf {
        self.d.worktrees_dir.with_file_name("git-in-progress")
    }

    fn making_file(&self, path: &Path) -> PathBuf {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        self.in_progress_dir().join(format!("worktree-{name}"))
    }

    /// `path` can take a new worktree: what an unfinished one left is gone, and so is the
    /// registration of a directory deleted by hand, which blocks `worktree add`.
    pub(super) async fn make_room(&self, repo: &Path, path: &Path) -> Result<(), CaptainError> {
        self.clear_unfinished(repo, path).await?;
        // Says so when the repository itself is not there.
        self.g(repo, &["rev-parse", "--git-dir"]).await?;
        forget_gone(repo, path)?;
        clear_stale_dir(path)?;
        mkdir_private(&self.d.worktrees_dir)
    }

    /// `git worktree add --quiet <args>`, making `path`. It counts as unfinished until
    /// [`Self::made`].
    pub(super) async fn add_worktree(
        &self,
        repo: &Path,
        path: &Path,
        args: &[&str],
    ) -> Result<(), CaptainError> {
        let note = self.making_file(path);
        if let Some(dir) = note.parent() {
            mkdir_private(dir)?;
        }
        std::fs::write(&note, "").map_err(|e| internal(format!("{}: {e}", note.display())))?;
        let mut all = vec!["worktree", "add", "--quiet"];
        all.extend(args);
        let opts = GitOptions {
            pid_file: Some(note),
            ..self.git_options(repo)
        };
        let added = {
            let _held = self.admin_turn(repo, &all).await;
            Box::pin(git_ok(repo, &all, &opts)).await
        };
        let Err(e) = added else {
            return Ok(());
        };
        // Git removes what it made when it is asked to end; not when it was killed.
        if let Err(left) = self.clear_unfinished(repo, path).await {
            tracing::warn!(path = %path.display(), error = %left, "half-made worktree not removed yet");
        }
        if args.first() == Some(&"-b") && self.branch_exists(repo, "quoll").await {
            return Err(CaptainError::new(ErrorCode::Conflict, taken(repo)));
        }
        Err(refused(e, path))
    }

    /// The worktree is complete and recorded: from here on what is in it is an agent's work, so
    /// no agent may start there while the note still says otherwise.
    pub fn made(&self, path: &Path) -> Result<(), CaptainError> {
        let note = self.making_file(path);
        match std::fs::remove_file(&note) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                Err(internal(format!("rm {}: {e}", note.display())))
            }
            _ => Ok(()),
        }
    }

    /// Captain began to make the worktree at `path` and did not get to the end.
    pub(super) fn unfinished(&self, path: &Path) -> bool {
        self.making_file(path).exists()
    }

    /// Held while the variants of a trial on `task_id` are made or cleared away.
    pub fn trying(&self, task_id: &str) -> Arc<tokio::sync::Mutex<()>> {
        lock_for(&self.trying, task_id)
    }

    /// The trials' variants whose dependencies a stopped daemon was still installing: no agent
    /// worked in them and no trial names them, so their directories and branches go.
    pub async fn clear_unfinished_variants(&self) {
        let Ok(rd) = std::fs::read_dir(self.in_progress_dir()) else {
            return;
        };
        for e in rd.filter_map(Result::ok) {
            let file = e.file_name().to_string_lossy().into_owned();
            let Some(name) = file.strip_prefix("worktree-") else {
                continue;
            };
            let Some((task_id, _)) = name.rsplit_once("-try-") else {
                continue;
            };
            let lock = self.trying(task_id);
            let _held = lock.lock().await;
            let path = self.d.worktrees_dir.join(name);
            // A trial started since then made it anew.
            if !self.unfinished(&path) {
                continue;
            }
            let gone = async {
                let repo = self.repo_for(Some(task_id)).await?;
                self.clear_variant(Path::new(&repo), &path, &format!("quoll/{name}"))
                    .await
            };
            if let Err(e) = gone.await {
                tracing::warn!(path = %path.display(), error = %e, "half-made variant not removed");
            }
        }
    }

    /// Takes away what an unfinished variant left. Its branch is Quoll's own: the note is written
    /// only after the check that there was none.
    pub(super) async fn clear_variant(
        &self,
        repo: &Path,
        path: &Path,
        branch: &str,
    ) -> Result<(), CaptainError> {
        if !self.unfinished(path) {
            return Ok(());
        }
        // The note goes last, so that a stop in the middle is finished by the next start.
        self.take_away(repo, path).await?;
        let target = branch_target(Some(&repo.to_string_lossy()), branch);
        self.delete_branch(&target).await?;
        self.made(path)
    }

    async fn clear_unfinished(&self, repo: &Path, path: &Path) -> Result<(), CaptainError> {
        self.require_owned(path)?;
        let admin = admin_dir(repo, path);
        if !self.unfinished(path) {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            let live = self
                .record_of(&name)?
                .is_some_and(|r| r.removed_at.is_none());
            if live || !admin.as_deref().is_some_and(|a| never_filled(a, path)) {
                return Ok(());
            }
        }
        self.take_away(repo, path).await?;
        self.made(path)
    }

    /// The directory of an unfinished worktree and its registration, once no git works there.
    async fn take_away(&self, repo: &Path, path: &Path) -> Result<(), CaptainError> {
        self.require_owned(path)?;
        leftover::end(&self.making_file(path), &path.to_string_lossy())
            .await
            .map_err(|why| internal(format!("{}: {why}; try again shortly", path.display())))?;
        remove_all(path)?;
        if let Some(admin) = admin_dir(repo, path).filter(|a| is_for(a, path)) {
            remove_all(&admin)?;
        }
        tracing::info!(path = %path.display(), "removed a worktree that was never finished");
        Ok(())
    }
}

/// Git keeps a branch as a file, so `quoll` leaves no room for `quoll/<task>`. Its own words
/// for that say nothing about what to do (exploratory G38, 12/22).
fn taken(repo: &Path) -> String {
    format!(
        "the repository has a branch named quoll, and next to it git cannot make Quoll's own branches (quoll/<task>). Rename it: {} branch -m quoll <new name>",
        git_in(repo)
    )
}

fn refused(e: GitError, path: &Path) -> CaptainError {
    if e.output.timed_out {
        return internal(format!(
            "git took too long to put the files into {} and was stopped ({}); nothing is left there, so it can be started again",
            path.display(),
            e.output.stderr
        ))
        .with_hint("set CAPTAIN_GIT_WRITE_TIMEOUT_S for the daemon if this repository needs longer");
    }
    e.into()
}

/// Git's own directory for the worktree at `path`, when it has one under that name.
pub(super) fn admin_dir(repo: &Path, path: &Path) -> Option<PathBuf> {
    let Ok(GitPin::At { common_dir, .. }) = pin_repo(repo) else {
        return None;
    };
    let dir = common_dir.join("worktrees").join(path.file_name()?);
    std::fs::symlink_metadata(&dir)
        .is_ok_and(|m| m.is_dir())
        .then_some(dir)
}

/// Whether the registration is `path`'s, or was cut off before it said whose it is.
pub(super) fn is_for(admin: &Path, path: &Path) -> bool {
    std::fs::read_to_string(admin.join("gitdir")).map_or(true, |back| {
        Path::new(back.trim())
            .parent()
            .is_some_and(|p| p.file_name() == path.file_name())
    })
}

/// Left by a Captain that kept no notes: git holds it `locked` while it fills it, and it has no
/// index before every file is there, so no agent ever worked in it.
fn never_filled(admin: &Path, path: &Path) -> bool {
    admin.join("locked").exists() && !admin.join("index").exists() && is_for(admin, path)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::domains::git::worktrees::WorktreeDeps;
    use crate::domains::proc;
    use crate::testkit::{create, init_repo, runtime_at, sh_git, store};

    const FILES: usize = 6;

    struct World {
        dir: tempfile::TempDir,
        repo: PathBuf,
        task: String,
        store: Arc<crate::store::Store>,
    }

    /// A repository whose checkout takes `FILES` * 0.4 s: a filter as slow as an LFS download.
    fn slow_repo() -> World {
        let dir = tempfile::tempdir().unwrap();
        // git names the real path, and a macOS temp dir lies behind a symlink.
        let root = dir.path().canonicalize().unwrap();
        let repo = root.join("ws");
        init_repo(&repo);
        std::fs::write(repo.join(".gitattributes"), "*.bin filter=slow\n").unwrap();
        for i in 0..FILES {
            std::fs::write(repo.join(format!("f{i}.bin")), format!("{i}\n")).unwrap();
        }
        sh_git(&repo, &["add", "-A"]);
        sh_git(&repo, &["commit", "-q", "-m", "files"]);
        sh_git(&repo, &["config", "filter.slow.smudge", "sleep 0.4; cat"]);
        let rt = runtime_at(&root.join("home"));
        let st = store(&rt);
        let task = create(&st, json!({"title": "t"})).id;
        World {
            dir,
            repo,
            task,
            store: st,
        }
    }

    impl World {
        fn worktrees(&self, timeout_s: &str) -> Arc<Worktrees> {
            let mut env = proc::host_env();
            env.insert("CAPTAIN_GIT_WRITE_TIMEOUT_S".into(), timeout_s.into());
            Worktrees::new(WorktreeDeps {
                store: Arc::clone(&self.store),
                workspace: self.repo.clone(),
                worktrees_dir: self.dir.path().join("home/worktrees"),
                git_env: Some(env),
                on_removed: None,
                integration: None,
            })
        }

        async fn starts(&self) {
            let w = self.worktrees("60").ensure(&self.task).await.unwrap();
            assert!(w.created);
            let path = Path::new(&w.path);
            assert!(path.join(format!("f{}.bin", FILES - 1)).exists());
            assert_eq!(sh_git(path, &["status", "--porcelain"]), "");
            assert!(!self.worktrees("60").unfinished(path));
        }
    }

    #[tokio::test]
    async fn a_checkout_cut_off_leaves_nothing_and_the_next_start_works() {
        let w = slow_repo();
        let wt = w.worktrees("1");
        let e = wt.ensure(&w.task).await.unwrap_err();
        assert!(e.body.message.contains("too long"), "{}", e.body.message);
        let path = PathBuf::from(wt.path_for(&w.task));
        assert!(!path.exists());
        assert!(!w.repo.join(".git/worktrees").join(&w.task).exists());
        w.starts().await;
    }

    #[tokio::test]
    async fn a_branch_in_the_way_of_captains_own_is_named_with_what_to_do() {
        let w = slow_repo();
        sh_git(&w.repo, &["branch", "quoll"]);
        let e = w.worktrees("60").ensure(&w.task).await.unwrap_err();
        assert_eq!(e.body.code, ErrorCode::Conflict);
        let rename = format!(
            "Rename it: git -C {} branch -m quoll <new name>",
            w.repo.display()
        );
        assert!(e.body.message.ends_with(&rename), "{}", e.body.message);
        sh_git(&w.repo, &["branch", "-m", "quoll", "mine"]);
        w.starts().await;
    }

    /// A daemon killed outright leaves its git running; the next one starts at once.
    #[tokio::test]
    async fn a_git_still_running_from_a_killed_daemon_is_ended_first() {
        use std::os::unix::process::CommandExt as _;
        let w = slow_repo();
        let wt = w.worktrees("60");
        let path = PathBuf::from(wt.path_for(&w.task));
        let note = wt.making_file(&path);
        std::fs::create_dir_all(note.parent().unwrap()).unwrap();
        let mut git = std::process::Command::new("git")
            .args(["worktree", "add", "--quiet", "-b", &wt.branch_of(&w.task)])
            .arg(&path)
            .current_dir(&w.repo)
            .process_group(0)
            .spawn()
            .unwrap();
        std::fs::write(&note, git.id().to_string()).unwrap();
        while !path.join("f0.bin").exists() {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        let reaper = std::thread::spawn(move || git.wait().unwrap().success());
        w.starts().await;
        assert!(!reaper.join().unwrap());
    }

    /// D2: git finished, but the daemon died before it recorded the worktree.
    #[tokio::test]
    async fn a_complete_worktree_nobody_recorded_is_made_again() {
        let w = slow_repo();
        let wt = w.worktrees("60");
        let path = PathBuf::from(wt.path_for(&w.task));
        let (branch, p) = (wt.branch_of(&w.task), path.to_string_lossy());
        wt.make_room(&w.repo, &path).await.unwrap();
        wt.add_worktree(&w.repo, &path, &["-b", &branch, &p])
            .await
            .unwrap();
        assert!(wt.unfinished(&path));
        w.starts().await;
    }

    /// What v0.3.2 left, which kept no notes; and a directory of somebody's own stays.
    #[tokio::test]
    async fn an_older_captains_half_is_removed_and_a_strangers_directory_is_not() {
        let w = slow_repo();
        let wt = w.worktrees("60");
        let path = PathBuf::from(wt.path_for(&w.task));
        std::fs::create_dir_all(&path).unwrap();
        std::fs::write(path.join("mine.txt"), "x").unwrap();
        let e = wt.ensure(&w.task).await.unwrap_err();
        assert!(e.body.message.contains("is not a worktree"));
        assert!(path.join("mine.txt").exists());
        let admin = w.repo.join(".git/worktrees").join(&w.task);
        std::fs::create_dir_all(&admin).unwrap();
        std::fs::write(admin.join("locked"), "initializing").unwrap();
        std::fs::write(admin.join("gitdir"), format!("{}/.git\n", path.display())).unwrap();
        w.starts().await;
        assert!(!path.join("mine.txt").exists());
    }
}
