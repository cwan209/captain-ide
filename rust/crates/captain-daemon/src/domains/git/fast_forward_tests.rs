use std::sync::Arc;

use nix::sys::signal::{Signal, kill};
use nix::unistd::Pid;

use super::*;
use crate::domains::git::land::{Landing, RETRIED, land};
use crate::domains::git::worktrees::WorktreeDeps;
use crate::domains::proc;
use crate::supervisor::proc_tree::{DEFUNCT, command_line, signal_group};
use crate::testkit::{init_repo, runtime_at, sh_git, store};

const FILES: usize = 6;

struct World {
    _dir: tempfile::TempDir,
    ws: PathBuf,
    home: PathBuf,
    prev: String,
    sha: String,
}

/// `next` changes, deletes and adds files over `main`; writing its files takes 0.3 s each, as an
/// LFS download would, until [`World::filter_gone`].
fn world() -> World {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("ws");
    init_repo(&ws);
    std::fs::write(ws.join(".gitattributes"), "*.bin filter=slow\n").unwrap();
    for i in 0..FILES {
        std::fs::write(ws.join(format!("m{i}.bin")), format!("old {i}\n")).unwrap();
    }
    std::fs::write(ws.join("gone.txt"), "going\n").unwrap();
    std::fs::write(ws.join("place"), "a file\n").unwrap();
    commit(&ws, "old");
    sh_git(&ws, &["checkout", "-q", "-b", "next"]);
    for i in 0..FILES {
        std::fs::write(ws.join(format!("m{i}.bin")), format!("new version {i}\n")).unwrap();
    }
    std::fs::remove_file(ws.join("gone.txt")).unwrap();
    std::fs::remove_file(ws.join("place")).unwrap();
    std::fs::create_dir_all(ws.join("place/deep")).unwrap();
    std::fs::write(ws.join("place/deep/a.bin"), "new file\n").unwrap();
    std::fs::write(ws.join("added.txt"), "new file\n").unwrap();
    commit(&ws, "new");
    let sha = sh_git(&ws, &["rev-parse", "HEAD"]);
    sh_git(&ws, &["checkout", "-q", "main"]);
    // Git's defaults. The cloud containers these tests also run in turn both off, which hides an
    // index that is out of date.
    sh_git(&ws, &["config", "core.trustctime", "true"]);
    sh_git(&ws, &["config", "core.checkStat", "default"]);
    let w = World {
        prev: sh_git(&ws, &["rev-parse", "HEAD"]),
        home: dir.path().join("home"),
        _dir: dir,
        ws,
        sha,
    };
    w.filter();
    w
}

/// Git writes the files itself, as it does where [`Swap`] cannot.
fn plain() -> World {
    let w = world();
    sh_git(&w.ws, &["update-index", "--assume-unchanged", "README.md"]);
    w
}

fn commit(ws: &Path, msg: &str) {
    sh_git(ws, &["add", "-A"]);
    sh_git(ws, &["commit", "-q", "-m", msg]);
}

impl World {
    /// A new daemon each time: nothing is remembered but what is on disk.
    fn wt(&self, timeout_s: &str) -> Arc<Worktrees> {
        let mut env = proc::host_env();
        env.insert("CAPTAIN_GIT_WRITE_TIMEOUT_S".into(), timeout_s.into());
        Worktrees::new(WorktreeDeps {
            store: store(&runtime_at(&self.home)),
            workspace: self.ws.clone(),
            worktrees_dir: self.home.join("worktrees"),
            git_env: Some(env),
            on_removed: None,
            integration: None,
        })
    }

    async fn land(&self, wt: &Worktrees) -> Landing {
        land(wt, &self.ws, "next", &self.sha, "main").await
    }

    fn status(&self) -> String {
        sh_git(
            &self.ws,
            &["status", "--porcelain", "--untracked-files=all"],
        )
    }

    fn is_as_before(&self) {
        assert_eq!(self.status(), "");
        assert_eq!(sh_git(&self.ws, &["rev-parse", "HEAD"]), self.prev);
        assert!(!self.ws.join(".git/index.lock").exists());
        assert!(self.ws.join("place").is_file());
        assert_eq!(self.wt("60").cut_off(), Vec::<PathBuf>::new());
    }

    /// The index has every file as it lies there now. `git status` would put that right by itself,
    /// so this comes before it.
    fn index_knows_the_files(&self) {
        use std::os::unix::fs::MetadataExt as _;
        let index = sh_git(&self.ws, &["ls-files", "--debug"]);
        let mut lines = index.lines();
        let mut seen = 0;
        while let (Some(file), Some(ctime)) = (lines.next(), lines.next()) {
            let m = std::fs::symlink_metadata(self.ws.join(file)).unwrap();
            let now = format!("ctime: {}:{}", m.ctime(), m.ctime_nsec());
            assert_eq!(ctime.trim(), now, "{file}");
            // mtime, dev, uid, size
            lines.nth(3);
            seen += 1;
        }
        assert!(seen > FILES);
    }

    async fn halfway(&self) {
        self.written(&self.ws.join("m1.bin")).await;
    }

    /// The new version of `m1.bin` is at `file`, and the ones after it are not there yet.
    async fn written(&self, file: &Path) {
        for _ in 0..3000 {
            if std::fs::read(file).is_ok_and(|b| b.starts_with(b"new")) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("{} was never written", file.display());
    }

    /// Where the new files are before they go into the checkout.
    fn staged(&self, wt: &Worktrees) -> PathBuf {
        let stage = wt.moving_file(&self.ws).with_extension("files");
        Swap::new_files(&stage)
    }

    fn filter(&self) {
        let slow = r#"sh -c 'c=$(cat); case "$c" in new*) sleep 0.3 ;; esac; echo "$c"'"#;
        sh_git(&self.ws, &["config", "filter.slow.smudge", slow]);
    }

    /// The files after `m1.bin` do not come at all: for what must hit git in the middle, however
    /// slow this machine is (on a loaded one git was done before the signal reached it).
    fn stuck(&self) {
        let filter = r#"sh -c 'c=$(cat); case "$c" in *[01]) ;; new\ version*) sleep 60 ;; esac; echo "$c"'"#;
        sh_git(&self.ws, &["config", "filter.slow.smudge", filter]);
    }

    /// Only the merge has to be slow, and it has read its config by now. Comparing would run the
    /// filter too, which a sandboxed git may refuse.
    fn filter_gone(&self) {
        sh_git(&self.ws, &["config", "--unset", "filter.slow.smudge"]);
    }

    /// The daemon is gone and its git with it, in the middle of the files.
    async fn killed(&self) -> Arc<Worktrees> {
        self.stuck();
        let wt = self.wt("60");
        let moving = tokio::spawn({
            let (wt, ws) = (Arc::clone(&wt), self.ws.clone());
            let (prev, sha) = (self.prev.clone(), self.sha.clone());
            async move { wt.fast_forward(&ws, "main", &prev, &sha).await }
        });
        self.halfway().await;
        self.filter_gone();
        let pid = wt.moving_file(&self.ws).with_extension("pid");
        let pid = std::fs::read_to_string(pid).unwrap().parse().unwrap();
        // Git before its filter, and dead before the abort asks it to end: asked, it tidies up.
        kill(Pid::from_raw(pid), Signal::SIGKILL).unwrap();
        let dead = |c: Option<String>| c.is_none_or(|c| c == DEFUNCT);
        for _ in 0..1000 {
            if dead(command_line(pid)) {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(dead(command_line(pid)), "git outlived SIGKILL");
        signal_group(pid, Signal::SIGKILL);
        moving.abort();
        let _ = moving.await;
        assert_eq!(sh_git(&self.ws, &["rev-parse", "HEAD"]), self.prev);
        // The tests are about what Captain does with the lock such a git leaves. Twice on a loaded
        // Mac there was none here, for a reason never found, so they do not depend on git for it.
        std::fs::write(self.ws.join(".git/index.lock"), "").unwrap();
        self.wt("60")
    }
}

#[tokio::test]
async fn a_merge_that_takes_too_long_leaves_the_checkout_as_it_was() {
    let w = plain();
    // The rest never comes, and there is time for the first files on a loaded machine: with 1 s
    // git was at times stopped before it had written any, and the test waited for them in vain.
    w.stuck();
    let wt = w.wt("5");
    let (landing, ()) = tokio::join!(w.land(&wt), async {
        w.halfway().await;
        w.filter_gone();
    });
    let Landing::Blocked(why) = landing else {
        panic!("landed")
    };
    assert!(why.contains("took too long"), "{why}");
    assert!(why.ends_with("merge --ff --no-edit next"), "{why}");
    w.is_as_before();
    assert!(matches!(w.land(&w.wt("60")).await, Landing::Merged(..)));
    assert_eq!(w.status(), "");
}

#[tokio::test]
async fn a_daemon_that_stops_ends_its_git_and_the_next_one_lands_the_work() {
    let w = plain();
    w.stuck();
    let wt = w.wt("60");
    tokio::select! {
        out = w.land(&wt) => panic!("{out:?}"),
        () = w.halfway() => {}
    }
    w.filter_gone();
    assert_eq!(wt.cut_off(), std::slice::from_ref(&w.ws));
    w.wt("60").put_right(&w.ws).await.unwrap();
    w.is_as_before();
    assert!(matches!(w.land(&w.wt("60")).await, Landing::Merged(..)));
}

#[tokio::test]
async fn a_lock_left_behind_is_named_and_never_removed() {
    let w = plain();
    let wt = w.killed().await;
    let before = w.status();
    let Landing::Blocked(why) = w.land(&wt).await else {
        panic!("landed")
    };
    let lock = w.ws.join(".git/index.lock");
    assert!(
        why.contains(&format!("run: rm {}", lock.display())),
        "{why}"
    );
    assert!(why.ends_with(RETRIED), "{why}");
    assert!(lock.exists());
    assert_eq!(w.status(), before);
    std::fs::remove_file(lock).unwrap();
    wt.put_right(&w.ws).await.unwrap();
    w.is_as_before();
}

#[tokio::test]
async fn what_the_person_changed_meanwhile_stays() {
    let w = plain();
    w.filter_gone();
    // There before, and empty: the beginning of any file.
    std::fs::write(w.ws.join("added.txt"), "").unwrap();
    let args = ["merge", "--ff-only", &w.sha];
    let wt = w.wt("60");
    assert_ne!(git(&w.ws, &args, &wt.git_options(&w.ws)).await.code, 0);
    let out = wt
        .fast_forward(&w.ws, "main", &w.prev, &w.sha)
        .await
        .unwrap();
    assert_ne!(out.code, 0);
    assert_eq!(w.status(), "?? added.txt");
    std::fs::remove_file(w.ws.join("added.txt")).unwrap();

    w.filter();
    let wt = w.killed().await;
    std::fs::remove_file(w.ws.join(".git/index.lock")).unwrap();
    std::fs::write(w.ws.join("m0.bin"), "mine\n").unwrap();
    // Cut off in the middle of writing one, and before writing another.
    std::fs::write(w.ws.join("m1.bin"), "new ver").unwrap();
    let _ = std::fs::remove_file(w.ws.join("m2.bin"));
    let left = wt.put_right(&w.ws).await.unwrap_err();
    assert_eq!(left, Left::Changed(vec!["m0.bin".into()]));
    assert_eq!(w.status(), "M m0.bin");
    assert_eq!(std::fs::read(w.ws.join("m0.bin")).unwrap(), b"mine\n");
}

/// D9: a stale lock on the branch. Git has written everything by the time it finds it.
#[tokio::test]
async fn a_branch_that_cannot_move_leaves_nothing_staged() {
    let w = plain();
    let lock = w.ws.join(".git/refs/heads/main.lock");
    std::fs::write(&lock, "").unwrap();
    let out = w.land(&w.wt("60")).await;
    assert!(
        matches!(&out, Landing::Blocked(why) if why.contains("git refused") && why.contains("main.lock")),
        "{out:?}"
    );
    std::fs::remove_file(&lock).unwrap();
    w.is_as_before();
}

#[tokio::test]
async fn files_are_swapped_in_and_nothing_is_left_over() {
    let w = world();
    let wt = w.wt("60");
    let landing = w.land(&wt).await;
    assert!(matches!(landing, Landing::Merged(..)), "{landing:?}");
    w.index_knows_the_files();
    w.filter_gone();
    assert_eq!(w.status(), "");
    assert_eq!(sh_git(&w.ws, &["rev-parse", "HEAD"]), w.sha);
    assert!(w.ws.join("place/deep/a.bin").is_file() && !w.ws.join("gone.txt").exists());
    let left = std::fs::read_dir(wt.in_progress_dir()).unwrap().count();
    assert_eq!(left, 0);
}

/// G36: git looked once, at the start, and then wrote over what was saved meanwhile.
#[tokio::test]
async fn what_the_person_saves_while_the_files_are_prepared_is_kept() {
    let w = world();
    let wt = w.wt("60");
    let staged = w.staged(&wt);
    let (landing, ()) = tokio::join!(w.land(&wt), async {
        w.written(&staged.join("m1.bin")).await;
        std::fs::write(w.ws.join("m4.bin"), "mine\n").unwrap();
        std::fs::write(w.ws.join("added.txt"), "mine too\n").unwrap();
        w.filter_gone();
    });
    let Landing::Blocked(why) = landing else {
        panic!("landed")
    };
    assert!(why.contains("not these files"), "{why}");
    assert!(why.contains("added.txt, m4.bin"), "{why}");
    assert_eq!(w.status(), "M m4.bin\n?? added.txt");
    let read = |f: &str| std::fs::read_to_string(w.ws.join(f)).unwrap();
    assert_eq!(
        (read("m4.bin"), read("added.txt")),
        ("mine\n".into(), "mine too\n".into())
    );
    assert_eq!(sh_git(&w.ws, &["rev-parse", "HEAD"]), w.prev);
}

#[tokio::test]
async fn preparing_that_takes_too_long_or_is_cut_off_changes_nothing() {
    let w = world();
    let Landing::Blocked(why) = w.land(&w.wt("1")).await else {
        panic!("landed")
    };
    assert!(why.contains("took too long"), "{why}");
    w.is_as_before();

    w.stuck();
    let wt = w.wt("60");
    let begun = w.staged(&wt).join("m1.bin");
    tokio::select! {
        out = w.land(&wt) => panic!("{out:?}"),
        () = w.written(&begun) => {}
    }
    w.filter_gone();
    assert_eq!(wt.cut_off(), std::slice::from_ref(&w.ws));
    w.wt("60").put_right(&w.ws).await.unwrap();
    w.is_as_before();
    assert!(matches!(w.land(&w.wt("60")).await, Landing::Merged(..)));
}

/// D9 again, with the files already swapped and the index already the new one.
#[tokio::test]
async fn swapped_files_are_taken_back_when_the_branch_cannot_move() {
    let w = world();
    let lock = w.ws.join(".git/refs/heads/main.lock");
    std::fs::write(&lock, "").unwrap();
    let out = w.land(&w.wt("60")).await;
    assert!(
        matches!(&out, Landing::Blocked(why) if why.contains("main.lock")),
        "{out:?}"
    );
    std::fs::remove_file(&lock).unwrap();
    w.index_knows_the_files();
    w.filter_gone();
    w.is_as_before();
}

/// Exploratory round 4, 12/23 (random sequences): switched right after the check, the person's new
/// branch got the work, and the history said that it was on main.
#[tokio::test]
async fn a_branch_switched_to_since_the_check_does_not_get_the_work() {
    for w in [world(), plain()] {
        sh_git(&w.ws, &["switch", "-q", "-c", "mine"]);
        let wt = w.wt("60");
        let out = wt
            .fast_forward(&w.ws, "main", &w.prev, &w.sha)
            .await
            .unwrap();
        assert_ne!(out.code, 0);
        assert!(out.stderr.contains("switched"), "{}", out.stderr);
        assert_eq!(
            sh_git(&w.ws, &["rev-parse", "mine", "main"]),
            format!("{0}\n{0}", w.prev)
        );
        w.is_as_before();
    }
}
