//! Keeps each tree's integration branch current (§19.3): a subtask that becomes done is merged into
//! its parent's branch at once, so the leader's worktree shows the result and the next subtask is
//! cut from it. A run that stops or goes idle has its task's commits recorded.
//!
//! A done subtask whose branch conflicts with its parent's goes back to a worker, which merges the
//! parent's branch into its own, resolves, and hands it over again (Luke 12/17, PR #158: workers
//! fix conflicts, they don't stop at them). Anything else, or a conflict that keeps coming back,
//! is an ask.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use captain_core::{AskKind, CreateAskParams, Run, Task, TaskIntent};
use captain_protocol::{AskReason, CaptainError};

use super::send_back::{SendBack, logged};
use super::ship::again::delivered;
use super::worktrees::{MergeProblem, Worktrees, branch_of};
use crate::bus::Subscription;
use crate::domain::{BoxFuture, Domain, Registry};
use crate::domains::asks::Asks;
use crate::events::Committed;
use crate::run_control::{RunChanged, short_id};
use crate::runtime::Runtime;
use crate::store::Store;

mod not_merged;
mod stacked;

/// How often a conflicting subtask goes back to a worker before a person or leader is asked.
/// Two: one fix, and one more for a sibling that landed while the first fix was being verified.
pub const MAX_CONFLICT_FIXES: usize = 2;
/// The task note that records each send-back; counting them bounds the retries across restarts.
pub(crate) const CONFLICT_NOTE: &str = "merge conflict:";

/// What a conflict card says in either form: how one from before cards had a reason is known.
const DOES_NOT_MERGE: &str = "\" does not merge into ";
const OWN_PR: &str = ") has its own PR, and it conflicts with another finished subtask";

/// A card that asks which of two subtasks' PRs goes first: `ship/stack.rs` closes it once one did.
pub(super) fn asks_for_order(a: &captain_core::Ask) -> bool {
    a.kind == AskKind::Stuck && a.author == "system" && a.body.contains(OWN_PR)
}

pub struct Integration {
    rt: Arc<Runtime>,
    pub(super) store: Arc<Store>,
    pub(super) worktrees: Arc<Worktrees>,
    asks: Arc<Asks>,
    /// How long to wait for a finished task's worker to stop before resuming its session.
    pub stop_wait: Duration,
    subs: Mutex<Vec<Subscription>>,
}

impl std::fmt::Debug for Integration {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Integration").finish_non_exhaustive()
    }
}

impl Integration {
    #[must_use]
    pub fn new(
        rt: Arc<Runtime>,
        store: Arc<Store>,
        worktrees: &Arc<Worktrees>,
        asks: Arc<Asks>,
    ) -> Arc<Self> {
        let me = Arc::new(Self {
            rt,
            store,
            worktrees: Arc::clone(worktrees),
            asks,
            stop_wait: Duration::from_secs(15),
            subs: Mutex::default(),
        });
        let weak = Arc::downgrade(&me);
        worktrees.set_on_merge_problem(Arc::new(move |p: &MergeProblem| {
            if let Some(me) = weak.upgrade() {
                let p = p.clone();
                tokio::spawn(async move { me.on_problem(p).await });
            }
        }));
        me
    }

    fn on_committed(self: &Arc<Self>, batch: &Committed) {
        for e in batch.0.iter() {
            if e.json.get("type").and_then(|v| v.as_str()) == Some("task.moved") {
                let (me, id) = (Arc::clone(self), e.entity_id.clone());
                tokio::spawn(async move {
                    if let Err(e) = me.moved(&id).await {
                        tracing::warn!(task = id, error = %e, "could not bring a moved task's work along");
                    }
                });
            }
        }
        let done = finished(batch);
        if done.is_empty() {
            return;
        }
        let me = Arc::clone(self);
        tokio::spawn(async move {
            let mut parents: Vec<String> = Vec::new();
            for id in done {
                if let Ok(Some(p)) = me
                    .store
                    .query(|c| c.task_get(&id))
                    .map(|t| t.task.task.parent_id)
                    && !parents.contains(&p)
                {
                    parents.push(p);
                }
            }
            for parent in parents {
                me.integrate(&parent).await;
            }
        });
    }

    fn on_run_changed(self: &Arc<Self>, run: &Run) {
        let Some(task_id) = run.task_id.clone() else {
            return;
        };
        if run.state != captain_core::RunState::Idle && !run.state.is_terminal() {
            return;
        }
        let me = Arc::clone(self);
        let run_id = run.id.clone();
        tokio::spawn(async move {
            if let Err(e) = me.worktrees.scan_commits(&task_id, Some(&run_id)).await {
                tracing::warn!(task = task_id, error = %e, "could not scan a task's commits");
            }
        });
    }

    async fn on_problem(&self, p: MergeProblem) {
        // Its branch is its own PR (`pr_units.rs`): the usual fix, merging the parent's branch in,
        // would put every other subtask's work into that PR. Those stacked on it take its change in;
        // how to order two that are not in order is a decision.
        let unit = self
            .store
            .query(|c| c.task_get(&p.task_id))
            .and_then(|t| self.worktrees.is_pr_unit(&t.task.task))
            .unwrap_or(false);
        if !p.conflicts.is_empty() {
            let sent = if unit {
                self.send_back_stacked(&p).await
            } else {
                self.send_back(&p).await
            };
            match sent {
                Ok(true) => return,
                Ok(false) => {}
                Err(e) => {
                    tracing::warn!(task = p.task_id, error = %e, "could not send a conflicting task back to a worker");
                }
            }
        }
        if let Err(e) = self.ask(&p, unit).await {
            tracing::error!(task = p.task_id, error = %e, "could not report a merge problem");
        }
    }

    async fn send_back(&self, p: &MergeProblem) -> Result<bool, CaptainError> {
        let task = self.store.query(|c| c.task_get(&p.task_id))?.task.task;
        if task.intent != TaskIntent::Done || task.archived_at.is_some() {
            return Ok(false);
        }
        let tries = self.conflict_fixes(&task.id)?;
        if tries >= MAX_CONFLICT_FIXES {
            return Ok(false);
        }
        let files = p.conflicts.join(", ");
        let log = format!(
            "{CONFLICT_NOTE} {} does not merge into {} ({files}); sent back to a worker to resolve ({} of {MAX_CONFLICT_FIXES})",
            p.branch,
            p.into,
            tries + 1
        );
        let back = SendBack {
            rt: &self.rt,
            store: &self.store,
            stop_wait: self.stop_wait,
        };
        let run = back.send(&task, log, &conflict_note(&task, p)).await?;
        tracing::info!(
            task = task.id,
            into = p.into,
            run = run.id,
            "conflicting subtask sent back to a worker"
        );
        Ok(true)
    }

    fn conflict_fixes(&self, task_id: &str) -> Result<usize, CaptainError> {
        let mark = format!("note: {CONFLICT_NOTE}");
        let logged = logged(&self.store, task_id)?;
        Ok(logged.iter().filter(|t| t.starts_with(&mark)).count())
    }

    async fn ask(&self, p: &MergeProblem, unit: bool) -> Result<(), CaptainError> {
        let task = self.store.query(|c| c.task_get(&p.task_id))?.task.task;
        // Cancelled or taken up again while git was asked: there is nothing to decide now.
        if task.intent != TaskIntent::Done || task.archived_at.is_some() {
            return Ok(());
        }
        let what = if p.conflicts.is_empty() {
            format!(
                "git said: {}",
                p.detail.chars().take(500).collect::<String>()
            )
        } else {
            format!("conflicts in {}", p.conflicts.join(", "))
        };
        let tried = self.conflict_fixes(&p.task_id)?;
        let after = if tried > 0 {
            format!(" A worker already tried to resolve it {tried} time(s).")
        } else {
            String::new()
        };
        let mut above = Vec::new();
        if unit && let Some(w) = self.store.query(|c| c.worktree_for_task(&p.task_id))? {
            let repo = std::path::Path::new(&w.repo);
            for t in self.worktrees.stacked_above(repo, &p.task_id).await? {
                if !delivered(&self.worktrees, repo, &branch_of(&t.id)).await {
                    above.push(t);
                }
            }
        }
        let body = if unit {
            let advice = self.advice(p, &above);
            format!(
                "\"{}\" (branch {}{OWN_PR} of this plan: {what}. {advice} Until then {}, where Captain collects the whole plan's work for the last check, lacks this subtask.",
                task.title, p.branch, p.into
            )
        } else {
            format!(
                "\"{}{DOES_NOT_MERGE}{} (branch {}): {what}.{after} Tasks cut from {} now will not have this work. Restart its worker with what to keep (`capi run start {}` after reopening it), or resolve it by hand; it merges on the next finish.",
                task.title,
                p.into,
                p.branch,
                p.into,
                short_id(&p.task_id)
            )
        };
        // After a restart the daemon meets the same conflict anew: a card more each time, seven of
        // them on a Mac (12/23). One card a subtask, and it says how things are now.
        let open = self.conflict_cards(Some(&p.task_id))?;
        if open.iter().any(|a| a.body == body) {
            return Ok(());
        }
        self.close(open, "the conflict changed")?;
        let cp = CreateAskParams {
            options: Vec::new(),
            reason: Some(AskReason::MergeConflict),
            kind: Some(AskKind::Stuck),
            task_id: Some(p.task_id.clone()),
            route_to: Some(self.asks.route_for(&p.task_id)?),
            body,
            run_id: None,
            request_id: None,
        };
        self.store
            .command_as("system", |c, ctx| c.ask_create(ctx, &cp))?;
        Ok(())
    }
}

impl Domain for Integration {
    fn name(&self) -> &'static str {
        "integration"
    }

    fn register(self: Arc<Self>, _: &mut Registry) -> Result<(), CaptainError> {
        Ok(())
    }

    fn start(self: Arc<Self>) -> BoxFuture<'static, Result<(), CaptainError>> {
        let a = Arc::clone(&self);
        let b = Arc::clone(&self);
        let subs = vec![
            self.rt.bus.on(move |c: &Committed| a.on_committed(c)),
            self.rt.bus.on(move |r: &RunChanged| b.on_run_changed(&r.0)),
        ];
        *self.subs.lock().unwrap_or_else(PoisonError::into_inner) = subs;
        Box::pin(async { Ok(()) })
    }

    fn stop(self: Arc<Self>) -> BoxFuture<'static, ()> {
        self.subs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        Box::pin(async {})
    }
}

/// What the worker is told: the conflict, and that resolving it is its job.
fn conflict_note(task: &Task, p: &MergeProblem) -> String {
    [
        format!(
            "[captain] Task {} \"{}\" was done, but its branch {} no longer merges into its parent's branch {}: other work landed there first. Conflicts in: {}. The task is open again; resolving this is your job.",
            short_id(&task.id),
            task.title,
            p.branch,
            p.into,
            p.conflicts.join(", ")
        ),
        format!("1. In this directory run `git merge {}`.", p.into),
        format!(
            "2. Fix every conflicted file so both sides' work survives (see what landed with `git log {b}..{i}` and `git diff {b}...{i}`), remove the markers, `git add` the files and `git commit --no-edit`. Never `git merge --abort` and leave it.",
            b = p.branch,
            i = p.into
        ),
        format!(
            "3. Run the task's checks again, log evidence, and hand it over: `capi task set {} --intent verify --expect-version <version from capi task get>`. It is verified again and merged when it is done.",
            task.id
        ),
        "Ask (`capi ask create`) only if the two sides truly contradict each other and you cannot tell which one is right.".to_owned(),
    ]
    .join("\n")
}

/// Tasks that just became done (the payload holds only the changed fields).
pub(crate) fn finished(batch: &Committed) -> Vec<String> {
    batch
        .0
        .iter()
        .filter(|e| e.json.get("type").and_then(|v| v.as_str()) == Some("task.updated"))
        .filter(|e| {
            e.json
                .pointer("/payload/after/intent")
                .and_then(|v| v.as_str())
                == Some("done")
        })
        .map(|e| e.entity_id.clone())
        .collect()
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use captain_core::domains::runs::TransitionParams;
    use captain_core::{AskListParams, Confidence, RunRole, RunState};
    use serde_json::json;

    use super::*;
    use crate::domains::git::worktrees::WorktreeDeps;
    use crate::testkit::{
        FakeRuns, RunCall, commit_file, create, init_repo, live_run, runtime_at, set_intent,
        settle, store,
    };

    #[tokio::test]
    async fn conflicting_subtask_goes_back_to_its_worker_then_to_an_ask() {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path().join("ws");
        init_repo(&ws);
        let rt = runtime_at(&dir.path().join("home"));
        let st = store(&rt);
        let runs = FakeRuns::new(&st);
        rt.plug_run_control(Arc::clone(&runs) as _).unwrap();
        let wt = Worktrees::new(WorktreeDeps {
            store: Arc::clone(&st),
            workspace: ws,
            worktrees_dir: dir.path().join("home/worktrees"),
            git_env: None,
            on_removed: None,
            integration: None,
        });
        let asks = Asks::new(Arc::clone(&rt), Arc::clone(&st));
        let integ = Integration::new(Arc::clone(&rt), Arc::clone(&st), &wt, asks);
        Arc::clone(&integ).start().await.unwrap();

        let root = create(&st, json!({"title": "root"}));
        let wr = wt.ensure(&root.id).await.unwrap();
        let a = create(&st, json!({"title": "a", "parentId": root.id}));
        let wa = wt.ensure(&a.id).await.unwrap();
        let worker = live_run(&st, Some(&a.id), RunRole::Worker);
        let ended = TransitionParams {
            id: worker.id.clone(),
            to: RunState::Exited,
            confidence: Confidence::Certain,
            signal: None,
            exit_code: Some(Some(0)),
        };
        st.command_as("system", |c, ctx| c.run_transition(ctx, &ended))
            .unwrap();
        commit_file(Path::new(&wa.path), "README.md", "from a\n");
        commit_file(Path::new(&wr.path), "README.md", "from root\n");

        for round in 1..=3 {
            set_intent(&st, &a.id, TaskIntent::Done);
            // The listener spawns integrate, which spawns on_problem. Real git: slow on a busy machine.
            for _ in 0..1000 {
                settle().await;
                tokio::time::sleep(Duration::from_millis(20)).await;
                let t = st.query(|c| c.task_get(&a.id)).unwrap().task.task;
                let asked = !st
                    .query(|c| c.ask_list(&AskListParams::default()))
                    .unwrap()
                    .items
                    .is_empty();
                if t.intent == TaskIntent::Todo || asked {
                    break;
                }
            }
            let t = st.query(|c| c.task_get(&a.id)).unwrap().task.task;
            let starts: Vec<_> = runs
                .calls()
                .into_iter()
                .filter_map(|c| match c {
                    RunCall::Start(r) => Some(r),
                    _ => None,
                })
                .collect();
            if round <= 2 {
                assert_eq!(t.intent, TaskIntent::Todo, "round {round}");
                assert_eq!(starts.len(), round);
                let last = starts.last().unwrap();
                assert!(last.brief.contains("git merge captain/"), "{}", last.brief);
                if round == 1 {
                    assert_eq!(
                        last.resume.as_ref().unwrap().from,
                        worker.id,
                        "resumes its session"
                    );
                }
                // The fake's worker is live; end it so the next round can resume it.
                for r in st.query(captain_core::Core::runs_active).unwrap() {
                    let p = TransitionParams {
                        id: r.run.id.clone(),
                        ..ended.clone()
                    };
                    st.command_as("system", |c, ctx| c.run_transition(ctx, &p))
                        .unwrap();
                }
            } else {
                assert_eq!(starts.len(), 2, "no third send-back");
                let asks = open_cards(&st);
                assert_eq!(asks.len(), 1);
                assert!(
                    asks[0]
                        .body
                        .contains("already tried to resolve it 2 time(s)"),
                    "{}",
                    asks[0].body
                );
                assert_eq!(asks[0].route_to, "user");
            }
            if round == 3 {
                a_restart_adds_no_card_and_a_merge_closes_it(&st, &wt, &integ, &root.id, &wa.path)
                    .await;
                return;
            }
            // A new commit on the child moves its head, so the next attempt is reported again.
            commit_file(Path::new(&wa.path), "a.txt", &format!("{round}\n"));
        }
    }

    fn open_cards(st: &Store) -> Vec<captain_core::Ask> {
        let p = AskListParams {
            state: Some(captain_core::AskState::Open),
            ..AskListParams::default()
        };
        st.query(|c| c.ask_list(&p)).unwrap().items
    }

    async fn a_restart_adds_no_card_and_a_merge_closes_it(
        st: &Arc<Store>,
        wt: &Arc<Worktrees>,
        integ: &Integration,
        root: &str,
        child: &str,
    ) {
        let open = || open_cards(st);
        let card = open().remove(0);
        assert!(card.is_for(AskReason::MergeConflict), "{card:?}");
        // A daemon that started since has not reported this conflict yet.
        let p = wt.integrate(root).await.unwrap().remove(0);
        integ.on_problem(p.clone()).await;
        assert_eq!(open(), std::slice::from_ref(&card));
        // Another conflict replaces it.
        let other = MergeProblem {
            conflicts: vec!["b.txt".into()],
            ..p.clone()
        };
        integ.on_problem(other).await;
        let now = open();
        assert_eq!(now.len(), 1);
        assert!(
            now[0].body.contains("conflicts in b.txt"),
            "{}",
            now[0].body
        );
        integ.integrate(root).await;
        assert_eq!(open().len(), 1, "it still conflicts");

        commit_file(Path::new(child), "README.md", "from root\n");
        let into = wt.integrate(root).await.unwrap();
        assert!(into.is_empty(), "{into:?}");
        integ.integrate(root).await;
        assert!(open().is_empty(), "{:?}", open());
    }
}
