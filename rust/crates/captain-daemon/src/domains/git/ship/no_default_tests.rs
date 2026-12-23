//! `main` renamed while a task ran, and repositories that never had one (exploratory MR7 and G5).

use super::landing::tests::Setup;
use crate::testkit::sh_git;

/// A finished task in a repository whose `main` was renamed meanwhile.
async fn finished() -> Setup {
    let s = Setup::new();
    let t = s.work("a", "a.txt", "a\n").await;
    sh_git(&s.ws, &["branch", "-m", "main", "trunk"]);
    s.passed(&t);
    s
}

async fn ship_it(s: &Setup) {
    let id = s.st.query(captain_core::Core::worktrees_all).unwrap()[0]
        .task_id
        .clone();
    s.ship.ship(&id).await.unwrap_or_default();
}

fn on_trunk(s: &Setup) -> bool {
    sh_git(&s.ws, &["ls-tree", "--name-only", "trunk"]).contains("a.txt")
}

#[tokio::test]
async fn work_lands_on_the_only_branch_there_is() {
    let s = finished().await;
    ship_it(&s).await;
    assert!(on_trunk(&s), "{:?}", s.asks());
    assert!(s.asks().is_empty(), "{:?}", s.asks());
}

#[tokio::test]
async fn between_several_branches_the_person_is_asked_and_then_it_lands() {
    let s = finished().await;
    // Checked out, but it is somebody's half-done work: never taken for the default.
    sh_git(&s.ws, &["switch", "-q", "-c", "feature"]);
    ship_it(&s).await;
    let asks = s.asks();
    let fix = format!(
        "`git -C {} config init.defaultBranch <branch>`",
        s.ws.display()
    );
    assert!(asks.len() == 1 && asks[0].contains(&fix), "{asks:?}");
    assert!(!asks[0].contains("bad revision"), "{asks:?}");

    sh_git(&s.ws, &["switch", "-q", "trunk"]);
    sh_git(&s.ws, &["config", "init.defaultBranch", "trunk"]);
    ship_it(&s).await;
    assert!(on_trunk(&s), "{:?}", s.asks());
}

/// Common with pull requests: the person works on their own branch and deleted the local main.
/// `gh` got `--base origin/main`, which GitHub does not know.
#[tokio::test]
async fn a_default_branch_that_is_only_on_origin_goes_by_its_plain_name() {
    let s = Setup::new();
    let origin = s.home.join("o.git");
    std::fs::create_dir_all(&s.home).unwrap();
    let at = origin.to_str().unwrap();
    sh_git(&s.ws, &["init", "-q", "--bare", at]);
    sh_git(&s.ws, &["remote", "add", "origin", at]);
    sh_git(&s.ws, &["push", "-q", "origin", "main"]);
    sh_git(&s.ws, &["switch", "-q", "-c", "feature"]);
    sh_git(&s.ws, &["branch", "-q", "-D", "main"]);
    for with_head in [false, true] {
        if with_head {
            sh_git(&s.ws, &["remote", "set-head", "origin", "main"]);
        }
        let full = s.wt.default_ref(&s.ws).await;
        assert_eq!(full, "refs/remotes/origin/main", "origin/HEAD: {with_head}");
        assert_eq!(s.wt.default_branch(&s.ws).await, "main");
    }
    let t = s.work("a", "a.txt", "a\n").await;
    s.pass(&t).await;
    let asks = s.asks();
    assert!(
        asks.len() == 1 && asks[0].contains("is on feature, not main"),
        "{asks:?}"
    );

    sh_git(&s.ws, &["switch", "-q", "main"]);
    s.ship.ship(&t.id).await.unwrap();
    assert_eq!(s.on_main("a.txt"), "a");
}
