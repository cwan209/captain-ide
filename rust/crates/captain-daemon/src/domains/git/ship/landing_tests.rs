use std::path::PathBuf;
use std::sync::Arc;

use captain_core::domains::runs::TransitionParams;
use captain_core::domains::tasks::IdParams;
use captain_core::{AskListParams, Confidence, RecordVerdictParams, RunRole, RunState, TaskIntent};
use serde_json::json;

use super::*;
use crate::domains::git::worktrees::{WorktreeDeps, Worktrees};
use crate::run_control::StartRunRequest;
use crate::runtime::Runtime;
use crate::store::Store;
use crate::testkit::{
    FakeRuns, RunCall, commit_file, create, init_repo, runtime_with, set_intent, sh_git, store,
};

pub struct Setup {
    _dir: tempfile::TempDir,
    pub rt: Arc<Runtime>,
    pub ws: PathBuf,
    pub home: PathBuf,
    pub st: Arc<Store>,
    pub wt: Arc<Worktrees>,
    runs: Arc<FakeRuns>,
    pub ship: Arc<ShipTrees>,
}

impl Setup {
    pub fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        // macOS keeps its temp directory behind a symlink, and the daemon names the real path.
        let root = dir.path().canonicalize().unwrap();
        let (ws, home) = (root.join("ws"), root.join("home"));
        init_repo(&ws);
        let rt = runtime_with(&home, &[("CAPTAIN_AUTO_PR", "1"), ("CAPTAIN_SANDBOX", "0")]);
        let st = store(&rt);
        let runs = FakeRuns::new(&st);
        rt.plug_run_control(Arc::clone(&runs) as _).unwrap();
        let wt = Worktrees::new(WorktreeDeps {
            store: Arc::clone(&st),
            workspace: ws.clone(),
            worktrees_dir: home.join("worktrees"),
            git_env: None,
            on_removed: None,
            integration: None,
        });
        let ship = ShipTrees::new(Arc::clone(&rt), Arc::clone(&st), Arc::clone(&wt));
        Self {
            _dir: dir,
            rt,
            ws,
            home,
            st,
            wt,
            runs,
            ship,
        }
    }

    /// Shipping as a daemon started now has it.
    pub fn next_daemon(&self) -> Arc<ShipTrees> {
        ShipTrees::new(
            Arc::clone(&self.rt),
            Arc::clone(&self.st),
            Arc::clone(&self.wt),
        )
    }

    pub fn verify_with(&self, command: &str) {
        std::fs::create_dir_all(&self.home).unwrap();
        let cfg = json!({"verify": {"commands": [command]}});
        std::fs::write(self.home.join("config.json"), cfg.to_string()).unwrap();
    }

    /// A top-level task cut from main as it is now, with one commit.
    pub async fn work(&self, title: &str, file: &str, text: &str) -> Task {
        let t = create(&self.st, json!({"title": title}));
        let w = self.wt.ensure(&t.id).await.unwrap();
        commit_file(Path::new(&w.path), file, text);
        t
    }

    pub async fn pass(&self, t: &Task) {
        self.passed(t);
        self.ship.ship(&t.id).await.unwrap();
    }

    /// Done and verified, with nothing shipped yet.
    pub fn passed(&self, t: &Task) {
        set_intent(&self.st, &t.id, TaskIntent::Done);
        let v: RecordVerdictParams = serde_json::from_value(json!({
            "taskId": t.id, "runId": null, "verifierRunId": null, "stage": "verifier",
            "result": "pass", "summary": "ok"
        }))
        .unwrap();
        self.st
            .command_as("system", |c, ctx| c.verdict_record(ctx, &v))
            .unwrap();
    }

    fn intent(&self, t: &Task) -> TaskIntent {
        self.ship.current(t).unwrap().intent
    }

    fn cards(&self) -> Vec<captain_core::Ask> {
        let asks = self.st.query(|c| c.ask_list(&AskListParams::default()));
        asks.unwrap().items
    }

    pub fn asks(&self) -> Vec<String> {
        self.cards().into_iter().map(|a| a.body).collect()
    }

    pub fn started(&self) -> Vec<StartRunRequest> {
        let starts = self.runs.calls().into_iter().filter_map(|c| match c {
            RunCall::Start(r) => Some(r),
            _ => None,
        });
        starts.collect()
    }

    /// The fake's runs stay live, and a live one is waited for before the next can start.
    fn end_runs(&self) {
        for r in self.st.query(captain_core::Core::runs_active).unwrap() {
            let p = TransitionParams {
                id: r.run.id,
                to: RunState::Exited,
                confidence: Confidence::Certain,
                signal: None,
                exit_code: Some(Some(0)),
            };
            self.st
                .command_as("system", |c, ctx| c.run_transition(ctx, &p))
                .unwrap();
        }
    }

    pub fn on_main(&self, file: &str) -> String {
        sh_git(&self.ws, &["show", &format!("main:{file}")])
    }

    fn landed_note(&self, t: &Task) -> String {
        let notes = logged(&self.st, &t.id).unwrap();
        notes
            .into_iter()
            .rfind(|n| n.starts_with(LANDED_NOTE))
            .unwrap_or_default()
    }
}

#[tokio::test]
async fn trees_that_finish_together_all_land_and_are_checked_on_top_of_each_other() {
    let s = Setup::new();
    s.verify_with("ls *.txt >> ../checked");
    let a = s.work("a", "a.txt", "a\n").await;
    let b = s.work("b", "b.txt", "b\n").await;
    let c = s.work("c", "c.txt", "c\n").await;
    tokio::join!(s.pass(&a), s.pass(&b), s.pass(&c));
    for f in ["a", "b", "c"] {
        assert_eq!(s.on_main(&format!("{f}.txt")), f);
        assert!(s.ws.join(format!("{f}.txt")).exists());
    }
    assert!(s.asks().is_empty(), "{:?}", s.asks());
    assert!(s.started().is_empty());
    // The first one landed as it was verified; the others ran the commands on the result.
    let ran = std::fs::read_to_string(s.home.join("worktrees/checked")).unwrap();
    assert_eq!(ran.lines().count(), 2 + 3, "{ran}");
    let again = [&a, &b, &c]
        .into_iter()
        .filter(|t| {
            s.landed_note(t)
                .contains("the verify commands passed again (ls")
        })
        .count();
    assert_eq!(again, 2);
    assert!(!s.home.join("landing-in-flight.json").exists());
}

#[tokio::test]
async fn without_verify_commands_the_note_says_the_two_were_not_run_together() {
    let s = Setup::new();
    let a = s.work("a", "a.txt", "a\n").await;
    let b = s.work("b", "b.txt", "b\n").await;
    s.pass(&a).await;
    s.pass(&b).await;
    assert!(!s.landed_note(&a).contains("Other work"));
    let note = s.landed_note(&b);
    assert!(note.contains("has no verify commands"), "{note}");
    assert_eq!(s.on_main("a.txt"), "a");
}

#[tokio::test]
async fn a_conflict_goes_back_to_a_worker_and_in_the_end_to_the_person() {
    let s = Setup::new();
    let a = s.work("a", "same.txt", "a\n").await;
    let b = s.work("b", "same.txt", "b\n").await;
    s.pass(&a).await;
    for round in 1..=MAX_FIXES {
        s.pass(&b).await;
        assert_eq!(s.intent(&b), TaskIntent::Todo);
        let starts = s.started();
        assert_eq!(starts.len(), round);
        let last = starts.last().unwrap();
        assert_eq!(last.role, RunRole::Worker);
        assert!(
            last.brief.contains("Run `git merge refs/heads/main`"),
            "{}",
            last.brief
        );
        assert!(last.brief.contains("Conflicts in: same.txt."));
        s.end_runs();
    }
    assert!(s.asks().is_empty());
    s.pass(&b).await;
    assert_eq!(s.intent(&b), TaskIntent::Done);
    let asks = s.asks();
    assert_eq!(asks.len(), 1);
    assert!(asks[0].contains("conflicts in same.txt. An agent already tried to fix it 3 time(s)."));
    assert!(asks[0].contains("Nothing is lost"), "{}", asks[0]);
    assert!(s.cards()[0].options.is_empty());
    assert_eq!(s.on_main("same.txt"), "a");
}

#[tokio::test]
async fn work_that_breaks_together_never_lands_and_goes_back_with_the_output() {
    let s = Setup::new();
    s.verify_with("if test -f a.txt -a -f b.txt; then echo they clash; exit 1; fi");
    let a = s.work("a", "a.txt", "a\n").await;
    let b = s.work("b", "b.txt", "b\n").await;
    s.pass(&a).await;
    let before = sh_git(&s.ws, &["rev-parse", "main"]);
    s.pass(&b).await;
    assert_eq!(sh_git(&s.ws, &["rev-parse", "main"]), before);
    assert_eq!(s.intent(&b), TaskIntent::Todo);
    let brief = s.started().pop().unwrap().brief;
    assert!(brief.contains("they clash"), "{brief}");
}

#[tokio::test]
async fn a_tree_with_subtasks_goes_back_to_a_leader() {
    let s = Setup::new();
    let a = s.work("a", "same.txt", "a\n").await;
    let b = s.work("b", "same.txt", "b\n").await;
    let kid = create(&s.st, json!({"title": "kid", "parentId": b.id}));
    set_intent(&s.st, &kid.id, TaskIntent::Done);
    s.pass(&a).await;
    s.pass(&b).await;
    let run = s.started().pop().unwrap();
    assert_eq!(run.role, RunRole::Leader);
    assert!(
        run.brief.contains("Add one subtask for it"),
        "{}",
        run.brief
    );
}

#[tokio::test]
async fn a_dirty_main_checkout_is_left_alone_and_the_branch_too() {
    let s = Setup::new();
    let a = s.work("a", "a.txt", "a\n").await;
    let b = s.work("b", "b.txt", "b\n").await;
    s.pass(&a).await;
    std::fs::write(s.ws.join("a.txt"), "mine\n").unwrap();
    let tip = || sh_git(&s.ws, &["rev-parse", &format!("captain/{}", b.id)]);
    let before = tip();
    s.pass(&b).await;
    assert_eq!(tip(), before);
    assert_eq!(
        std::fs::read_to_string(s.ws.join("a.txt")).unwrap(),
        "mine\n"
    );
    assert!(s.asks()[0].contains("has uncommitted changes"));
}

#[tokio::test]
async fn a_card_closes_once_the_person_merged_the_work_or_the_task_is_open_again() {
    let s = Setup::new();
    let a = s.work("a", "a.txt", "a\n").await;
    let b = s.work("b", "b.txt", "b\n").await;
    std::fs::write(s.ws.join("README.md"), "mine\n").unwrap();
    s.pass(&a).await;
    s.pass(&b).await;
    let open = || {
        let p = AskListParams {
            state: Some(captain_core::AskState::Open),
            ..AskListParams::default()
        };
        let asks = s.st.query(|c| c.ask_list(&p)).unwrap().items;
        asks.into_iter()
            .filter_map(|x| x.task_id)
            .collect::<Vec<_>>()
    };
    s.ship.close_settled_cards().await.unwrap();
    assert_eq!(open().len(), 2);
    let branch = format!("captain/{}", a.id);
    sh_git(&s.ws, &["stash", "-q"]);
    sh_git(&s.ws, &["merge", "-q", "--no-edit", &branch]);
    s.ship.close_settled_cards().await.unwrap();
    assert_eq!(open(), std::slice::from_ref(&b.id));
    set_intent(&s.st, &b.id, TaskIntent::Todo);
    s.ship.close_settled_cards().await.unwrap();
    assert!(open().is_empty());
}

#[tokio::test]
async fn a_task_archived_before_its_turn_says_so_and_lands_once_it_is_back() {
    let s = Setup::new();
    let a = s.work("a", "a.txt", "a\n").await;
    let b = s.work("b", "b.txt", "b\n").await;
    s.passed(&b);
    let id = IdParams::new(b.id.clone());
    s.st.command_as("user", |c, ctx| c.task_archive(ctx, &id))
        .unwrap();
    let state = s.wt.inspect(&b.id).await.unwrap();
    assert_eq!(s.wt.remove_subtree(&state).await.unwrap(), 1);
    s.pass(&a).await;
    s.ship.ship(&b.id).await.unwrap();
    let asks = s.asks();
    assert_eq!(asks.len(), 1);
    assert!(
        asks[0].contains("was archived before its turn"),
        "{}",
        asks[0]
    );
    assert!(!asks[0].contains("kept getting new commits"), "{}", asks[0]);

    s.st.command_as("user", |c, ctx| c.task_unarchive(ctx, &id))
        .unwrap();
    s.ship.ship(&b.id).await.unwrap();
    assert_eq!(s.on_main("a.txt"), "a");
    assert_eq!(s.on_main("b.txt"), "b");
}
