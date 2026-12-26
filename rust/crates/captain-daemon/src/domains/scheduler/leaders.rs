//! One leader run per top-level task that is being worked on (§11): started when the task has
//! approved subtasks still to do, told about changes in its tree, stopped when the task is
//! finished. Like workers, a leader is started at most once per task (`tasks.leader_run_id` records
//! it); a crashed leader is resumed by recovery, an ended one waits for a person.

mod far_over;
mod reopened;
mod waking;

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use captain_core::domains::runs::RunListParams;
use captain_core::domains::tasks::SetLeaderParams;
use captain_core::{Core, Run, RunRole, RunState, TaskIntent, TaskNode, TaskPhase};
use captain_protocol::CaptainError;
use serde_json::Value;

use super::away::Away;
use super::finished::last_words;
use super::shadow::{Step, acting};
use super::stuck::{clear_start_failure, raise_start_failure, start_blocked};
use super::took::sized_brief;
use super::unsplit::left_before_split;
use crate::domains::git::integration::CONFLICT_NOTE;
use crate::domains::git::send_back::logged;
use crate::domains::lessons::giving;
use crate::domains::runs::ended_for_restart;
use crate::domains::runs::service::early_exit::never_worked;
use crate::domains::runs::service::overtaken;
use crate::domains::tasks::inherit::model_and_effort;
use crate::domains::verify::Verify;
use crate::own_lock::{self, OwnGuard};
use crate::run_control::{StartRunRequest, StopOptions, short_id};
use crate::runtime::Runtime;
use crate::store::Store;
use waking::News;

pub(super) fn finished(intent: TaskIntent) -> bool {
    matches!(intent, TaskIntent::Done | TaskIntent::Cancelled)
}

/// A run that holds or is about to hold a process.
pub(super) fn alive(r: &Run) -> bool {
    r.state == RunState::Queued || r.state.is_live()
}

async fn stop_leader(rt: &Runtime, run_id: &str, root_id: &str) {
    // Their job is over: ending them is a normal exit, not a kill (#103 Mac mini).
    let opts = StopOptions {
        finished: true,
        ..StopOptions::default()
    };
    match rt.run_control().stop_run(run_id, opts).await {
        Ok(_) => tracing::info!(
            task = root_id,
            run = run_id,
            "leader stopped: its job is over"
        ),
        Err(err) => tracing::warn!(run = run_id, error = %err, "could not stop a leader"),
    }
}

#[derive(Debug, Default)]
pub(super) struct State {
    notes: HashMap<String, Vec<News>>,
    pub(super) told_done: HashSet<String>,
    /// Subtasks far beyond their estimate that their leader heard of.
    told_far_over: HashSet<String>,
    /// Roots whose leader failed to start, at that version: retried once the task changes.
    failed: HashMap<String, i64>,
    /// Starts, of workers too, that wait for the network.
    pub(super) away: Away,
    /// Leaders of finished trees that may still end their turn, and since when.
    ending: HashMap<String, Instant>,
    /// A subtask still being merged, which kept its tree from its check in this pass.
    pub(super) joining: Option<String>,
}

#[derive(Debug)]
pub struct Leaders {
    pub(super) rt: Arc<Runtime>,
    pub(super) store: Arc<Store>,
    /// Set when verification runs on its own: a tree whose subtasks are all done is handed to it.
    /// Unset: the leader is asked to do it.
    pub(super) verify: Option<Arc<Verify>>,
    state: Mutex<State>,
}

impl Leaders {
    #[must_use]
    pub fn new(rt: Arc<Runtime>, store: Arc<Store>, verify: Option<Arc<Verify>>) -> Self {
        Self {
            rt,
            store,
            verify,
            state: Mutex::new(State::default()),
        }
    }

    pub(super) fn lock(&self) -> OwnGuard<'_, State> {
        own_lock::lock(&self.state)
    }

    /// Its merge conflict just went back to a worker. A leader that handed the task over again took
    /// it from that worker, and the conflict stayed (exploratory D14).
    fn has_conflict(&self, task_id: &str) -> Result<bool, CaptainError> {
        let mark = format!("note: {CONFLICT_NOTE}");
        let logged = logged(&self.store, task_id)?;
        Ok(logged.last().is_some_and(|l| l.starts_with(&mark)))
    }

    /// Someone set a task back to todo. Finished before: that its subtasks are done is no news, so
    /// it is not verified again before anything changed in it. Paused or cancelled, also in the
    /// middle of its check: it is handed over again.
    fn taken_up(
        &self,
        task_id: &str,
        was: Option<&str>,
        is_root: bool,
    ) -> Result<(), CaptainError> {
        let again = match was {
            Some("blocked") => true,
            // Done before it was cancelled, it is as finished as one reopened from done.
            Some("cancelled") => self.store.query(|c| c.news_since_last_status(task_id))?,
            Some("done") => false,
            _ => return Ok(()),
        };
        if again {
            self.lock().told_done.remove(task_id);
        } else if is_root {
            self.lock().told_done.insert(task_id.to_owned());
        }
        Ok(())
    }

    /// Work that came under `parent` reopened what was done from there up, and no pass saw it open:
    /// all of that is to be checked again.
    fn checked_no_more(&self, nodes: &HashMap<String, TaskNode>, parent: Option<&str>) {
        let mut up = parent;
        let mut told = self.lock();
        while let Some(n) = up.and_then(|id| nodes.get(id)) {
            told.told_done.remove(&n.task.id);
            up = n.task.parent_id.as_deref();
        }
    }

    /// An open task that was moved can be finished before the next pass, and then nobody handed the
    /// part it came to over again (exploratory test, 12/26).
    fn moved_in(&self, nodes: &HashMap<String, TaskNode>, e: &Value) {
        let after = |key: &str| e["payload"]["after"][key].as_str();
        if e["type"] == "task.moved" && !matches!(after("intent"), Some("done" | "cancelled")) {
            self.checked_no_more(nodes, after("parentId"));
        }
    }

    /// Collect what a leader should hear about; sent on the next pass, one message per leader.
    pub fn observe(&self, events: &[Arc<Value>]) -> Result<(), CaptainError> {
        let nodes = self.store.query(Core::task_nodes)?;
        let root_of = |id: &str| -> Option<&TaskNode> {
            let mut n = nodes.get(id)?;
            let mut seen = HashSet::new();
            while let Some(p) = &n.task.parent_id {
                if !seen.insert(n.task.id.clone()) {
                    break;
                }
                match nodes.get(p) {
                    Some(up) => n = up,
                    None => break,
                }
            }
            Some(n)
        };
        let intent_of = |e: &Value, side: &str| {
            e.get("payload")
                .and_then(|p| p.get(side))
                .and_then(|s| s.get("intent"))
                .and_then(Value::as_str)
                .map(str::to_owned)
        };
        for e in events {
            let kind = e.get("type").and_then(Value::as_str).unwrap_or_default();
            let actor = e.get("actor").and_then(Value::as_str).unwrap_or_default();
            let entity_id = e
                .get("entityId")
                .and_then(Value::as_str)
                .unwrap_or_default();
            // The daemon's own state changes count too (a task it sets to verify or done after a
            // PASS): on the Mac mini (12/17) a leader never heard that a middle task went to verify.
            let moved = kind == "task.updated" && intent_of(e, "before") != intent_of(e, "after");
            if actor == "system" && kind != "run.ended" && !moved {
                continue;
            }
            self.moved_in(&nodes, e);
            if kind == "task.updated" {
                let Some(intent) = intent_of(e, "after") else {
                    continue;
                };
                let (Some(task), Some(root)) = (nodes.get(entity_id), root_of(entity_id)) else {
                    continue;
                };
                let is_root = task.task.id == root.task.id;
                if intent == "todo" && actor != "system" {
                    self.taken_up(entity_id, intent_of(e, "before").as_deref(), is_root)?;
                }
                if is_root {
                    continue;
                }
                // It held nothing above it open while it was a draft (core: `finished_draft`).
                if intent == "done" && task.task.phase == TaskPhase::Draft {
                    self.checked_no_more(&nodes, task.task.parent_id.as_deref());
                }
                if root
                    .task
                    .leader_run_id
                    .as_ref()
                    .is_some_and(|l| actor == format!("run:{l}"))
                {
                    continue;
                }
                let before = intent_of(e, "before");
                let more = self.about_move(entity_id, before.as_deref(), &intent, actor)?;
                let line = format!(
                    "Subtask {} \"{}\" is now {intent}.{more}",
                    short_id(&task.task.id),
                    task.task.title
                );
                // Its verifier starts by itself, and the leader hears the result.
                let wakes = intent != "verify" || self.verify.is_none();
                self.keep(&root.task.id, News { line, wakes });
            } else if kind == "run.ended" {
                let run = self.store.query(|c| c.run_get(entity_id))?.run;
                // A run the daemon started again at once (trust dialog) did not stop the worker's
                // work.
                let Some(task_id) = run.task_id.as_deref() else {
                    continue;
                };
                if run.role != RunRole::Worker || ended_for_restart(&run) {
                    continue;
                }
                let (Some(task), Some(root)) = (nodes.get(task_id), root_of(task_id)) else {
                    continue;
                };
                if task.task.id == root.task.id {
                    continue;
                }
                // Read as an accident, the leader started it again after 15 s (real Claude, 12/25).
                let by_person = self.rt.run_control().stopped_by_person(&run.id);
                let by = if by_person {
                    " The person stopped it themselves: do not start it again, and give its work to no other agent, until they say so. The rest of the tree goes on."
                } else {
                    ""
                };
                let line = format!(
                    "Worker {} on \"{}\" stopped ({}); the task is {}.{by}",
                    short_id(&run.id),
                    task.task.title,
                    run.state.as_str(),
                    task.task.intent.as_str()
                );
                let wakes = by_person || !self.work_is_over(task.task.intent);
                self.keep(&root.task.id, News { line, wakes });
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_lines)]
    pub async fn pass(&self) -> Result<(), CaptainError> {
        let nodes = self.store.query(Core::task_nodes)?;
        let mut kids: HashMap<String, Vec<TaskNode>> = HashMap::new();
        for n in nodes.values() {
            if let (Some(p), None) = (&n.task.parent_id, &n.task.archived_at) {
                kids.entry(p.clone()).or_default().push(n.clone());
            }
        }
        for list in kids.values_mut() {
            list.sort_by(|a, b| {
                a.task
                    .ord
                    .total_cmp(&b.task.ord)
                    .then_with(|| a.task.id.cmp(&b.task.id))
            });
        }
        let subtree = |id: &str| -> Vec<TaskNode> {
            let mut out = Vec::new();
            let mut stack = vec![id.to_owned()];
            let mut seen = HashSet::new();
            while let Some(cur) = stack.pop() {
                if !seen.insert(cur.clone()) {
                    continue;
                }
                for c in kids.get(&cur).into_iter().flatten() {
                    out.push(c.clone());
                    // What a cancelled part left undone is nothing to wait for (exploratory TQ80).
                    if c.task.intent != TaskIntent::Cancelled {
                        stack.push(c.task.id.clone());
                    }
                }
            }
            out
        };
        let mut roots: Vec<&TaskNode> = nodes
            .values()
            .filter(|n| n.task.parent_id.is_none() && n.task.archived_at.is_none())
            .collect();
        roots.sort_by(|a, b| a.task.id.cmp(&b.task.id));
        self.end_below_top(&nodes).await?;
        for root in roots {
            let below = subtree(&root.task.id);
            // Finished, its leader ends below like that of any tree.
            if below.is_empty() && !finished(root.task.intent) {
                self.end_planning(root).await?;
                continue;
            }
            let leader = self.current_leader(root)?;
            let is_alive = leader.as_ref().is_some_and(alive);

            if finished(root.task.intent) {
                // Every live leader of the tree, not only the recorded one. One that answers the
                // person's question about the finished tree stays.
                let answering = |r: &Run| self.rt.run_control().is_follow_up(&r.id);
                let others: Vec<Run> = self
                    .runs_of(&root.task.id)?
                    .into_iter()
                    .filter(|r| {
                        r.role == RunRole::Leader
                            && alive(r)
                            && !answering(r)
                            && leader.as_ref().is_none_or(|l| l.id != r.id)
                    })
                    .collect();
                if let (Some(l), true) = (&leader, is_alive)
                    && !answering(l)
                {
                    self.end(l, &root.task.id).await;
                }
                for r in others {
                    self.end(&r, &root.task.id).await;
                }
                continue;
            }
            // Paused by the person (#663): no leader starts until it is back to todo.
            if root.task.intent == TaskIntent::Blocked {
                continue;
            }
            let open: Vec<&TaskNode> = below.iter().filter(|n| !finished(n.task.intent)).collect();
            // A finished tree whose check fails again (a person's `t` after tightening
            // acceptance) is back in todo with every subtask done: no leaf to start, and its
            // leader was stopped. Left so it sat for good on the Mac mini (12/17) and the person's
            // answer reached nobody. A new leader takes the failure; one per failed check, so a
            // leader that quits isn't restarted.
            let failed_check = if open.is_empty()
                && root.task.intent == TaskIntent::Todo
                && root.task.phase == TaskPhase::Approved
            {
                self.unanswered_failure(&root.task.id, &below)?
            } else {
                None
            };
            if let (Some(fc), false) = (&failed_check, is_alive) {
                if leader
                    .as_ref()
                    .is_some_and(|l| l.created_at >= fc.created_at)
                {
                    continue;
                }
                if self.blocked(root)? {
                    continue;
                }
                let id = &root.task.id;
                let tail = if fc.route_to == "user" {
                    format!(
                        "The failed check (ask {}) is with the person; you can't answer it. If you think nothing needs to change, tell them why with `capi ask create --task-id {id} --body \"…\"`. Their answer comes to you.",
                        fc.id
                    )
                } else {
                    format!(
                        "If nothing needs to change, answer the ask {} and say why. The person may answer it too; you will hear that.",
                        fc.id
                    )
                };
                // In its brief, not as news: news waits for the next pass, which may not come.
                self.start(
                    root,
                    Some(format!(
                        "## Checked again: it no longer holds\n\nThis task was finished, then checked again, and it no longer holds:\n{}\n\nAdd subtasks for what is missing (`capi task new <title> --parent {id} --phase draft …`, then `capi plan approve` each new subtask: this task is approved already); Quoll checks the task again once they are done. {tail}",
                        fc.body
                    )),
                    None,
                )
                .await;
                continue;
            }
            if !is_alive {
                self.check_without_leader(root, &below, &kids).await?;
            }
            let leader =
                leader.filter(|l| is_alive || !(left_before_split(l, &below) || never_worked(l)));
            let Some(leader) = leader else {
                // Start only for a plan that is under way: approved and with work left.
                if root.task.phase != TaskPhase::Approved || open.is_empty() {
                    continue;
                }
                if !open.iter().any(|n| n.task.phase == TaskPhase::Approved) {
                    continue;
                }
                if self.blocked(root)? {
                    continue;
                }
                self.start(root, None, None).await;
                continue;
            };
            if !is_alive {
                // A person reopened the finished tree, or work in it (#254), resumed a paused one
                // (#663) or restored an archived one (D16): it needs its leader again to merge and
                // verify. Once per reopen: the new leader is newer than it.
                if root.task.intent == TaskIntent::Todo
                    && root.task.phase == TaskPhase::Approved
                    && !open.is_empty()
                    && self
                        .store
                        .query(|c| c.reopened_since_run(&root.task.id, &leader.id))?
                    && !self.blocked(root)?
                {
                    self.start(
                        root,
                        Some("## Reopened\n\nThis task was finished, paused or archived, and the person took it up again: work in it is to be done again. Its open subtasks are started for you; merge and verify as before.".to_owned()),
                        Some(&leader.id),
                    )
                    .await;
                }
                continue;
            }
            // A task between the root and the leaves is never a ready leaf, so no worker takes
            // it: once its own subtasks are done it is verified like the root (blackbox
            // m3/journey, 12/17).
            for mid in &below {
                let own = kids.get(&mid.task.id).map_or(&[][..], Vec::as_slice);
                if own.is_empty()
                    || mid.task.intent != TaskIntent::Todo
                    || mid.task.phase != TaskPhase::Approved
                {
                    continue;
                }
                if !own.iter().all(|c| finished(c.task.intent)) {
                    self.lock().told_done.remove(&mid.task.id);
                    continue;
                }
                if self.worker_hands_over(&mid.task.id)? || self.not_joined(own)? {
                    continue;
                }
                if !self.lock().told_done.insert(mid.task.id.clone()) {
                    continue;
                }
                if self.verify.is_none() {
                    self.note(
                        &root.task.id,
                        format!(
                            "Every subtask of {} \"{}\" is done or cancelled. Check it against its acceptance, then set it to verify.",
                            short_id(&mid.task.id),
                            mid.task.title
                        ),
                    );
                } else {
                    self.hand_over(mid, &root.task.id).await;
                }
            }
            // Not while its last check's failure is open: checking again before anyone acted on
            // it would only fail again. A draft has nothing to check: its leader folded the only
            // subtask back into it (Mac mini, 12/25).
            if open.is_empty()
                && root.task.phase == TaskPhase::Approved
                && failed_check.is_none()
                && !self.not_joined(&below)?
                && self.lock().told_done.insert(root.task.id.clone())
            {
                if root.task.intent == TaskIntent::Verify {
                    // Being checked already. This daemon has not handed it over itself when it
                    // started after that: the leader was then told to do it, at every restart.
                } else if self.verify.is_none() || root.task.intent != TaskIntent::Todo {
                    self.note(
                        &root.task.id,
                        "Every subtask is done or cancelled. Check the result against this task's acceptance, then set it to verify.".into(),
                    );
                } else {
                    // Done by the daemon, not left to the leader: on the Mac mini (12/16) a Haiku
                    // leader had a command refused here, decided it could not set verify, and the
                    // tree sat for 13 min.
                    self.hand_over(root, &root.task.id).await;
                }
            }
            if !open.is_empty() {
                self.lock().told_done.remove(&root.task.id);
            }
            self.flush(root, &leader.id).await;
        }
        Ok(())
    }

    fn blocked(&self, root: &TaskNode) -> Result<bool, CaptainError> {
        let id = &root.task.id;
        if self.rt.run_control().start_waits(Some(id)) || self.lock().away.waits(id, Instant::now())
        {
            return Ok(true);
        }
        // A change that came during the start is older than the card and yet unheard of.
        if let Some(version) = self.lock().failed.get(&root.task.id) {
            return Ok(*version == root.task.version);
        }
        self.store
            .query(|c| start_blocked(c, &root.task.id, &root.task.updated_at, &self.rt.started_at))
    }

    pub(super) fn runs_of(&self, task_id: &str) -> Result<Vec<Run>, CaptainError> {
        Ok(self
            .store
            .query(|c| {
                c.run_list(&RunListParams {
                    task_id: Some(task_id.to_owned()),
                    limit: Some(200),
                    ..RunListParams::default()
                })
            })?
            .items)
    }

    fn set_leader(&self, root_id: &str, run_id: &str) -> Result<(), CaptainError> {
        let p = SetLeaderParams {
            id: root_id.to_owned(),
            run_id: run_id.to_owned(),
        };
        self.store
            .command_as("system", |c, ctx| c.task_set_leader(ctx, &p))?;
        Ok(())
    }

    /// A tree moved under another task keeps its leader, but is a root no more: nobody ended that
    /// leader once its task was finished (exploratory test 12/23).
    async fn end_below_top(&self, nodes: &HashMap<String, TaskNode>) -> Result<(), CaptainError> {
        for r in self.store.query(Core::runs_active)? {
            let task = r.run.task_id.as_ref().and_then(|t| nodes.get(t));
            if let Some(n) = task
                && n.task.parent_id.is_some()
                && finished(n.task.intent)
                && r.run.role == RunRole::Leader
                && alive(&r.run)
                && !self.rt.run_control().is_follow_up(&r.run.id)
            {
                self.end(&r.run, &n.task.id).await;
            }
        }
        Ok(())
    }

    /// The tree's leader run. After a daemon restart the recorded run is interrupted and a resumed
    /// run carries on its session; follow the resume chain and record the newest one, or the
    /// leader would hear nothing and never be stopped.
    fn current_leader(&self, root: &TaskNode) -> Result<Option<Run>, CaptainError> {
        let leaders: Vec<Run> = self
            .runs_of(&root.task.id)?
            .into_iter()
            .filter(|r| r.role == RunRole::Leader)
            .collect();
        // A leader someone started by hand (`capi run start --role leader`) is the tree's leader
        // too: unrecorded, the scheduler started a second one beside it, and finishing the tree
        // stopped only that one (#182 thread, 12/17).
        let adopt = |run: &Run| -> Result<Option<Run>, CaptainError> {
            self.set_leader(&root.task.id, &run.id)?;
            tracing::info!(task = root.task.id, run = run.id, "leader adopted");
            Ok(Some(run.clone()))
        };
        let live = leaders.iter().find(|r| alive(r));
        let Some(recorded) = &root.task.leader_run_id else {
            return live.map_or(Ok(None), adopt);
        };
        let mut leader = self.store.query(|c| c.run_get(recorded))?.run;
        if alive(&leader) {
            return Ok(Some(leader));
        }
        let mut seen = HashSet::from([leader.id.clone()]);
        while let Some(next) = leaders.iter().find(|r| {
            r.resumed_from.as_deref() == Some(leader.id.as_str()) && !seen.contains(&r.id)
        }) {
            seen.insert(next.id.clone());
            leader = next.clone();
        }
        if !alive(&leader)
            && let Some(l) = live
        {
            return adopt(l);
        }
        if &leader.id == recorded {
            return Ok(Some(leader));
        }
        self.set_leader(&root.task.id, &leader.id)?;
        tracing::info!(task = root.task.id, run = leader.id, "leader resumed");
        Ok(Some(leader))
    }

    /// Every subtask of `task` is done: set it to verify and start its verifier (§13).
    pub(super) async fn hand_over(&self, task: &TaskNode, root_id: &str) {
        let which = if task.task.id == root_id {
            "this task".to_owned()
        } else {
            format!("{} \"{}\"", short_id(&task.task.id), task.task.title)
        };
        acting(&self.rt.bus, &task.task.id, Step::HandOver, "leaders");
        // Not the version this pass began with: recording the leader that a restart resumed has
        // moved it on since, and the tree was then never handed over (Mac mini, 12/22).
        let moved = self.store.move_task(&task.task.id, |_, t| {
            Ok(match t.intent {
                TaskIntent::Todo => TaskIntent::Verify,
                other => other,
            })
        });
        let res = match moved {
            // The person cancelled or paused it, or it is being checked already.
            Ok(false) => return,
            Ok(true) => match &self.verify {
                Some(v) => v.verify_or_tell(&task.task.id, "leaders").await.map(|_| ()),
                None => Ok(()),
            },
            Err(e) => Err(e),
        };
        match res {
            Ok(()) => self.keep(root_id, News {
                line: format!("Every subtask of {which} is done or cancelled. Quoll set it to verify and started its verifier against its acceptance; you will hear the result. If it fails, decide what to change."),
                wakes: false,
            }),
            Err(err) => {
                tracing::warn!(task = task.task.id, error = %err, "could not hand a finished tree to verification");
                self.note(
                    root_id,
                    format!("Every subtask of {which} is done or cancelled. Check the result against its acceptance, then set it to verify."),
                );
            }
        }
    }

    /// Whether the leader started; a failure is logged and filed as an ask. `before`: the run
    /// whose conversation it goes on in, when that is possible.
    async fn start(&self, root: &TaskNode, extra: Option<String>, before: Option<&str>) -> bool {
        // A model takes seconds for it, so before the last look at whether a leader may still start
        // (exploratory HS160, 12/24).
        let id = &root.task.id;
        if let Err(err) = giving::prepare(&self.rt, &self.store, id, RunRole::Leader).await {
            tracing::error!(task = id, error = %err, "could not pick the lessons of a tree");
        }
        // Leaders of other trees may have started first, seconds each: the person may have
        // cancelled, paused or archived this one meanwhile.
        let now = self.store.query(|c| c.task_get(&root.task.id));
        if now.is_ok_and(|n| {
            n.task.task.intent != root.task.intent
                || n.task.task.archived_at != root.task.archived_at
        }) {
            return false;
        }
        let started = self.start_inner(root, extra, before).await;
        match started {
            Ok(()) => true,
            // The person finished or paused the task meanwhile.
            Err(err) if overtaken(&err) => false,
            Err(err) if self.lock().away.again(id, &err, Instant::now()) => {
                tracing::warn!(task = id, error = %err, "no leader started: the network is away");
                false
            }
            Err(err) => {
                self.lock()
                    .failed
                    .insert(root.task.id.clone(), root.task.version);
                tracing::error!(task = root.task.id, error = %err, "could not start a leader");
                // Only a log line before (12/17): the tree just sat there, and nobody saw why.
                if let Err(ask_err) = raise_start_failure(
                    &self.store,
                    &root.task.id,
                    &root.task.title,
                    &root.task.updated_at,
                    "the leader of",
                    &err,
                ) {
                    tracing::error!(error = %ask_err, "could not raise an ask");
                }
                false
            }
        }
    }

    async fn start_inner(
        &self,
        root: &TaskNode,
        extra: Option<String>,
        before: Option<&str>,
    ) -> Result<(), CaptainError> {
        let (model, effort) =
            model_and_effort(&self.rt, &self.store, &root.task, RunRole::Leader).await?;
        let brief = giving::brief(&self.rt, &self.store, &root.task.id)?.brief;
        let mut brief = sized_brief(&self.rt, &self.store, &brief, &root.task.id, false);
        if let Some(e) = extra {
            brief.push_str("\n\n");
            brief.push_str(&e);
        }
        let model = model.unwrap_or_else(|| self.rt.config.default_model.clone());
        let mut req = StartRunRequest::new(&root.task.id, RunRole::Leader, brief, model);
        req.effort = effort;
        let rc = self.rt.run_control();
        let run = match before {
            Some(prev) => rc.take_up_again(prev, req).await?,
            None => rc.start_run(req, "system").await?,
        };
        self.set_leader(&root.task.id, &run.id)?;
        self.lock().notes.remove(&root.task.id);
        tracing::info!(task = root.task.id, run = run.id, "leader started");
        self.lock().away.over(&root.task.id);
        clear_start_failure(&self.store, &root.task.id)?;
        Ok(())
    }

    /// Stops the leader of a finished tree, once it has said its last words. A pass does not wait
    /// for them.
    async fn end(&self, run: &Run, root_id: &str) {
        if run.state != RunState::Working {
            return self.stop(&run.id, root_id).await;
        }
        let now = Instant::now();
        let mut st = self.lock();
        st.ending
            .retain(|_, at| now.duration_since(*at) < last_words::LIMIT);
        if st.ending.contains_key(&run.id) {
            return;
        }
        st.ending.insert(run.id.clone(), now);
        drop(st);
        let (rt, store) = (Arc::clone(&self.rt), Arc::clone(&self.store));
        let (run, root) = (run.id.clone(), root_id.to_owned());
        tokio::spawn(async move {
            if last_words::said(&rt, &store, &root, &run).await {
                stop_leader(&rt, &run, &root).await;
            }
        });
    }

    pub(super) async fn stop(&self, run_id: &str, root_id: &str) {
        stop_leader(&self.rt, run_id, root_id).await;
    }
}
