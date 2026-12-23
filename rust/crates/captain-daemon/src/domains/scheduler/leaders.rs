//! One leader run per top-level task that is being worked on (§11): started when the task has
//! approved subtasks still to do, told about changes in its tree, stopped when the task is
//! finished. Like workers, a leader is started at most once per task (`tasks.leader_run_id` records
//! it); a crashed leader is resumed by recovery, an ended one waits for a person.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use captain_adapters::Origin;
use captain_core::domains::runs::RunListParams;
use captain_core::domains::tasks::{SetLeaderParams, TaskPatch, UpdateParams};
use captain_core::{
    Ask, AskKind, AskListParams, AskState, Core, Run, RunRole, RunState, TaskIntent, TaskNode,
    TaskPhase,
};
use captain_protocol::CaptainError;
use serde_json::Value;

use super::finished::last_words;
use super::leader_guide::leader_brief;
use super::stuck::{clear_start_failure, raise_start_failure, start_blocked};
use super::unsplit::left_before_split;
use crate::domains::git::integration::CONFLICT_NOTE;
use crate::domains::git::send_back::logged;
use crate::domains::runs::ended_for_restart;
use crate::domains::runs::service::early_exit::never_worked;
use crate::domains::runs::service::overtaken;
use crate::domains::text::utf16_prefix;
use crate::domains::verify::Verify;
use crate::run_control::{StartRunRequest, StopOptions, short_id};
use crate::runtime::Runtime;
use crate::store::Store;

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
    notes: HashMap<String, Vec<String>>,
    pub(super) told_done: HashSet<String>,
    /// Roots whose leader failed to start, at that version: retried once the task changes.
    failed: HashMap<String, i64>,
    /// Leaders of finished trees that may still end their turn, and since when.
    ending: HashMap<String, Instant>,
}

#[derive(Debug)]
pub struct Leaders {
    rt: Arc<Runtime>,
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

    pub(super) fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn note(&self, root_id: &str, line: String) {
        self.lock()
            .notes
            .entry(root_id.to_owned())
            .or_default()
            .push(line);
    }

    /// Its merge conflict just went back to a worker. A leader that handed the task over again took
    /// it from that worker, and the conflict stayed (exploratory D14).
    fn has_conflict(&self, task_id: &str) -> Result<bool, CaptainError> {
        let mark = format!("note: {CONFLICT_NOTE}");
        let logged = logged(&self.store, task_id)?;
        Ok(logged.last().is_some_and(|l| l.starts_with(&mark)))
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
            if kind == "task.updated" {
                let Some(intent) = intent_of(e, "after") else {
                    continue;
                };
                let (Some(task), Some(root)) = (nodes.get(entity_id), root_of(entity_id)) else {
                    continue;
                };
                if task.task.id == root.task.id {
                    // The person reopened the finished tree: that its subtasks are done is no
                    // news, so it is not verified again before anything changed in it.
                    let was = intent_of(e, "before");
                    if intent == "todo"
                        && actor != "system"
                        && matches!(was.as_deref(), Some("done" | "cancelled"))
                    {
                        self.lock().told_done.insert(root.task.id.clone());
                    }
                    continue;
                }
                if root
                    .task
                    .leader_run_id
                    .as_ref()
                    .is_some_and(|l| actor == format!("run:{l}"))
                {
                    continue;
                }
                // The person's 标为卡住 is a pause (#663): not a problem for the leader to solve.
                let paused = if intent == "blocked" && actor == "user" {
                    " The person paused it: leave it, and its subtasks, until they set it back to todo."
                } else if intent == "todo" && actor == "system" && self.has_conflict(entity_id)? {
                    " Captain sent it back to a worker to resolve a merge conflict: leave it, that worker hands it over again."
                } else {
                    ""
                };
                self.note(
                    &root.task.id,
                    format!(
                        "Subtask {} \"{}\" is now {intent}.{paused}",
                        short_id(&task.task.id),
                        task.task.title
                    ),
                );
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
                self.note(
                    &root.task.id,
                    format!(
                        "Worker {} on \"{}\" stopped ({}); the task is {}.",
                        short_id(&run.id),
                        task.task.title,
                        run.state.as_str(),
                        task.task.intent.as_str()
                    ),
                );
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
                    stack.push(c.task.id.clone());
                }
            }
            out
        };
        let mut roots: Vec<&TaskNode> = nodes
            .values()
            .filter(|n| n.task.parent_id.is_none() && n.task.archived_at.is_none())
            .collect();
        roots.sort_by(|a, b| a.task.id.cmp(&b.task.id));
        for root in roots {
            let below = subtree(&root.task.id);
            if below.is_empty() {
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
                        "## Checked again: it no longer holds\n\nThis task was finished, then checked again, and it no longer holds:\n{}\n\nAdd subtasks for what is missing (`capi task new <title> --parent {id} --phase draft …`, then `capi plan approve` each new subtask: this task is approved already); Captain checks the task again once they are done. {tail}",
                        fc.body
                    )),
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
                self.start(root, None).await;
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
                // A worker is resolving its merge conflict and hands it over itself.
                if self
                    .runs_of(&mid.task.id)?
                    .iter()
                    .any(|r| r.role == RunRole::Worker && alive(r))
                {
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
            // it would only fail again.
            if open.is_empty()
                && failed_check.is_none()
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
        if self.lock().failed.get(&root.task.id) == Some(&root.task.version)
            || self.rt.run_control().start_waits(Some(&root.task.id))
        {
            return Ok(true);
        }
        self.store
            .query(|c| start_blocked(c, &root.task.id, &root.task.updated_at))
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
        // Not the version this pass began with: recording the leader that a restart resumed has
        // moved it on since, and the tree was then never handed over (Mac mini, 12/22).
        let expect_version = self
            .store
            .query(|c| c.task_get(&task.task.id))
            .map_or(task.task.version, |g| g.task.task.version);
        let p = UpdateParams {
            id: task.task.id.clone(),
            expect_version,
            patch: TaskPatch {
                intent: Some(TaskIntent::Verify),
                ..TaskPatch::default()
            },
        };
        let res = match self
            .store
            .command_as("system", |c, ctx| c.task_update(ctx, &p))
        {
            Ok(_) => match &self.verify {
                Some(v) => v.verify_or_tell(&task.task.id).await.map(|_| ()),
                None => Ok(()),
            },
            Err(e) => Err(e),
        };
        match res {
            Ok(()) => self.note(
                root_id,
                format!("Every subtask of {which} is done or cancelled. Captain set it to verify and started its verifier against its acceptance; you will hear the result. If it fails, decide what to change."),
            ),
            Err(err) => {
                tracing::warn!(task = task.task.id, error = %err, "could not hand a finished tree to verification");
                self.note(
                    root_id,
                    format!("Every subtask of {which} is done or cancelled. Check the result against its acceptance, then set it to verify."),
                );
            }
        }
    }

    async fn flush(&self, root: &TaskNode, leader_id: &str) {
        let Some(lines) = self.lock().notes.remove(&root.task.id) else {
            return;
        };
        if lines.is_empty() {
            return;
        }
        let snapshot = match self.snapshot(root, leader_id) {
            Ok(s) => s,
            Err(err) => {
                tracing::warn!(leader = leader_id, error = %err, "could not describe the tree");
                String::new()
            }
        };
        let text = format!(
            "[captain] News in your tree \"{}\":\n{}\n\n{snapshot}",
            root.task.title,
            lines
                .iter()
                .map(|l| format!("- {l}"))
                .collect::<Vec<_>>()
                .join("\n")
        );
        if let Err(err) = self
            .rt
            .run_control()
            .send_to_run(leader_id, &text, Origin::System)
            .await
        {
            tracing::warn!(leader = leader_id, error = %err, "could not tell the leader");
        }
    }

    /// Where the tree stands, sent with every piece of news so the leader need not look it up: on
    /// the Mac mini (12/16) a Haiku leader polled `task tree` and `ask list` until its context
    /// reached 224k tokens and it cost 95% of the run.
    fn snapshot(&self, root: &TaskNode, leader_id: &str) -> Result<String, CaptainError> {
        self.store.query(|c| {
            let nodes = c.task_nodes()?;
            let mut lines = Vec::new();
            let mut stack: Vec<(String, usize)> = vec![(root.task.id.clone(), 0)];
            let mut seen = HashSet::new();
            while let Some((id, depth)) = stack.pop() {
                if !seen.insert(id.clone()) {
                    continue;
                }
                let mut kids: Vec<&TaskNode> = nodes
                    .values()
                    .filter(|n| {
                        n.task.parent_id.as_deref() == Some(id.as_str())
                            && n.task.archived_at.is_none()
                    })
                    .collect();
                kids.sort_by(|a, b| a.task.ord.total_cmp(&b.task.ord));
                // Depth first in order: push in reverse, and emit each line when it is popped.
                for n in kids.into_iter().rev() {
                    stack.push((n.task.id.clone(), depth + 1));
                }
                if id != root.task.id
                    && let Some(n) = nodes.get(&id)
                {
                    lines.push(format!(
                        "{}- {} \"{}\": {}",
                        "  ".repeat(depth - 1),
                        n.task.id,
                        n.task.title,
                        n.task.intent.as_str()
                    ));
                }
            }
            let asks: Vec<String> = c
                .ask_list(&AskListParams {
                    state: Some(AskState::Open),
                    route_to: Some(format!("leader:{leader_id}")),
                    limit: Some(20),
                    ..AskListParams::default()
                })?
                .items
                .iter()
                .map(|a| {
                    format!(
                        "- {} ({}): {}",
                        a.id,
                        a.kind.as_str(),
                        utf16_prefix(a.body.split('\n').next().unwrap_or_default(), 160)
                    )
                })
                .collect();
            let mut out = vec![format!(
                "Tree now (version {} of {}):",
                root.task.version, root.task.id
            )];
            out.extend(lines);
            out.push(if asks.is_empty() {
                "No open asks for you.".to_owned()
            } else {
                format!("Open asks for you:\n{}", asks.join("\n"))
            });
            Ok(out.join("\n"))
        })
    }

    /// Whether the leader started; a failure is logged and filed as an ask.
    async fn start(&self, root: &TaskNode, extra: Option<String>) -> bool {
        // Leaders of other trees may have started first, seconds each: the person may have
        // cancelled, paused or archived this one meanwhile.
        let now = self.store.query(|c| c.task_get(&root.task.id));
        if now.is_ok_and(|n| {
            n.task.task.intent != root.task.intent
                || n.task.task.archived_at != root.task.archived_at
        }) {
            return false;
        }
        let started = self.start_inner(root, extra).await;
        match started {
            Ok(()) => true,
            // The person finished or paused the task meanwhile.
            Err(err) if overtaken(&err) => false,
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
    ) -> Result<(), CaptainError> {
        let brief = self.store.query(|c| c.task_brief(&root.task.id))?.brief;
        let mut brief = leader_brief(&brief, &root.task.id, false);
        if let Some(e) = extra {
            brief.push_str("\n\n");
            brief.push_str(&e);
        }
        let model = root
            .task
            .model
            .clone()
            .unwrap_or_else(|| self.rt.config.default_model.clone());
        let mut req = StartRunRequest::new(&root.task.id, RunRole::Leader, brief, model);
        req.effort.clone_from(&root.task.effort);
        let run = self.rt.run_control().start_run(req, "system").await?;
        self.set_leader(&root.task.id, &run.id)?;
        self.lock().notes.remove(&root.task.id);
        tracing::info!(task = root.task.id, run = run.id, "leader started");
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

    /// The open `verify_fail` ask on a tree's root that nothing has answered yet: no subtask
    /// changed since it was filed. Once one has (the leader added work and it got done), the tree
    /// is checked again.
    fn unanswered_failure(
        &self,
        root_id: &str,
        below: &[TaskNode],
    ) -> Result<Option<Ask>, CaptainError> {
        let ask = self
            .store
            .query(|c| {
                c.ask_list(&AskListParams {
                    task_id: Some(root_id.to_owned()),
                    state: Some(AskState::Open),
                    limit: Some(200),
                    ..AskListParams::default()
                })
            })?
            .items
            .into_iter()
            .find(|a| a.kind == AskKind::VerifyFail);
        Ok(ask.filter(|a| !below.iter().any(|n| n.task.updated_at > a.created_at)))
    }
}
