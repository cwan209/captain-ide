//! The rule that no task stands still in silence: an approved, unfinished task has an agent at work,
//! waits for one to be free, waits for another task, is being checked, or has a card in Needs you.
//! This finds the tasks for which none of that holds. Many places move a task on, each for its own
//! case, and most of the 12/22 exploratory finds (Y2, G8, X3) were a case none of them had.
//!
//! What a person decided is not a stall: a paused tree, a draft, a task they never started or
//! stopped themselves, an agent they talk to in its terminal. An agent that set its own subtask
//! blocked paused nothing: its leader was told, and may have done nothing with it (exploratory test
//! 12/23). But when drafts are all that is left
//! under an approved task, the person may have forgotten them: the tree showed "running" for good
//! (exploratory test 12/23).

use std::collections::{HashMap, HashSet};

use captain_core::domains::runs::RunListParams;
use captain_core::domains::tasks::TaskNodes;
use captain_core::domains::trials::{TrialFull, TrialListParams};
use captain_core::{
    Ask, AskKind, AskListParams, AskState, Core, ReadEventsParams, Run, RunRole, RunState,
    TaskIntent, TaskNode, TaskPhase, TrialState, VerdictResult,
};
use captain_protocol::CaptainError;

use super::watchdog::is_ours;
use crate::domains::policies::typed_input::TYPED_MARK;

/// How `runs` marks a run that was queued when the daemon stopped (runs/service/recovery.rs).
const NEVER_STARTED: &str = "reconciler:never_started";

/// Why nothing moves a task.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Why {
    /// It waits for a check that is not running.
    NotChecked,
    /// Every subtask is finished, and the task itself went to no check.
    NotHandedOver,
    /// Every subtask is finished and the task was checked since, and found wanting. `said`: what the
    /// check found; `leader`: who heard it and is still there.
    NotPassed {
        leader: Option<String>,
        said: String,
    },
    /// A version was picked from its trial, which finishes the task, and it is not finished (D17).
    NotAdopted,
    /// Its eval ended and holds it until someone picks (exploratory P67). `passed`: a result did.
    NotPicked { trial: String, passed: bool },
    /// It may start, there is room, and nobody started it.
    NotStarted,
    /// Its agent, this run, ended and left it unfinished.
    Ended(String),
    /// A draft whose leader, this run, ended before the person was asked about its plan.
    NotPlanned(String),
    /// Its agent sits at its prompt, and so does everyone else in the tree.
    Quiet(String),
    /// Its agent, this run, could not finish it and set it blocked, and everyone in the tree is quiet.
    Blocked(String),
    /// Its agent waits for something only a person can give, and no card says so.
    Waiting(String),
    /// All that is left under it are drafts nobody approved, by their titles.
    OnlyDrafts(Vec<String>),
}

/// The newest agent that did the task's work itself, in no eval.
pub(super) fn last_worker(c: &Core, task: &str) -> Result<Option<Run>, CaptainError> {
    last_run(c, task, RunRole::Worker)
}

/// The newest leader of a task that is still a draft: it was to write the plan.
pub(super) fn last_planner(c: &Core, task: &str) -> Result<Option<Run>, CaptainError> {
    let draft = c.task_get(task)?.task.task.phase == TaskPhase::Draft;
    if !draft {
        return Ok(None);
    }
    last_run(c, task, RunRole::Leader)
}

fn last_run(c: &Core, task: &str, role: RunRole) -> Result<Option<Run>, CaptainError> {
    let runs = c
        .run_list(&RunListParams {
            task_id: Some(task.to_owned()),
            limit: Some(200),
            ..RunListParams::default()
        })?
        .items;
    Ok(runs
        .into_iter()
        .filter(|r| r.role == role && r.trial_id.is_none())
        .max_by(|a, b| a.created_at.cmp(&b.created_at).then(a.id.cmp(&b.id))))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Still {
    pub task: String,
    pub root: String,
    pub title: String,
    pub why: Why,
    /// Give it longer: an agent may be waiting on purpose, or the person judging it themselves.
    pub slow: bool,
    /// When anything last happened to it.
    pub moved: String,
}

/// What the rule reads besides the database.
pub(super) struct Outside<'a> {
    /// Tasks the scheduler would start, had it room, and whether it has.
    pub startable: HashSet<String>,
    pub room: bool,
    /// An agent is being started on it, and has no run yet.
    pub preparing: &'a dyn Fn(&str) -> bool,
    pub checking: &'a dyn Fn(&str) -> bool,
    pub background: &'a dyn Fn(&str) -> bool,
    /// Whether checks start by themselves.
    pub auto_verify: bool,
}

struct Look<'a> {
    c: &'a Core,
    out: &'a Outside<'a>,
    nodes: TaskNodes,
    kids: HashMap<String, Vec<String>>,
    runs: HashMap<String, Vec<Run>>,
    /// Open cards the person sees, without the watchdog's own.
    cards: HashMap<String, Vec<Ask>>,
}

/// A card that asks nothing: its run went on after a restart (the desktop app hides it too).
fn is_note(a: &Ask) -> bool {
    a.kind == AskKind::Interrupted && a.body.contains(" was resumed as ")
}

fn at_work(r: &Run) -> bool {
    r.taken_over
        || matches!(
            r.state,
            RunState::Queued | RunState::Starting | RunState::Working
        )
}

fn finished(n: &TaskNode) -> bool {
    matches!(n.task.intent, TaskIntent::Done | TaskIntent::Cancelled)
}

/// Every task that stands still, in the order a person would read them.
pub(super) fn still(c: &Core, out: &Outside<'_>) -> Result<Vec<Still>, CaptainError> {
    let look = Look::new(c, out)?;
    let mut found = Vec::new();
    for n in look.nodes.values() {
        if let Some((why, slow)) = look.why(n)? {
            found.push(Still {
                task: n.task.id.clone(),
                root: look.root(n).task.id.clone(),
                title: n.task.title.clone(),
                why,
                slow,
                moved: look.moved(n)?,
            });
        }
    }
    let ord = |id: &str| look.nodes.get(id).map_or(0.0, |n| n.task.ord);
    found.sort_by(|a, b| {
        a.root
            .cmp(&b.root)
            .then_with(|| ord(&a.task).total_cmp(&ord(&b.task)))
            .then_with(|| a.task.cmp(&b.task))
    });
    Ok(found)
}

impl<'a> Look<'a> {
    fn new(c: &'a Core, out: &'a Outside<'a>) -> Result<Self, CaptainError> {
        let nodes = c.task_nodes()?;
        let mut kids: HashMap<String, Vec<String>> = HashMap::new();
        for n in nodes.values() {
            if let (Some(p), None) = (&n.task.parent_id, &n.task.archived_at) {
                kids.entry(p.clone()).or_default().push(n.task.id.clone());
            }
        }
        let mut runs: HashMap<String, Vec<Run>> = HashMap::new();
        for r in c.runs_active()? {
            if let Some(t) = r.run.task_id.clone() {
                runs.entry(t).or_default().push(r.run);
            }
        }
        let open = c.ask_all(&AskListParams {
            state: Some(AskState::Open),
            route_to: Some("user".into()),
            ..AskListParams::default()
        })?;
        let mut cards: HashMap<String, Vec<Ask>> = HashMap::new();
        for a in open {
            if let Some(t) = a.task_id.clone().filter(|_| !is_ours(&a) && !is_note(&a)) {
                cards.entry(t).or_default().push(a);
            }
        }
        Ok(Self {
            c,
            out,
            nodes,
            kids,
            runs,
            cards,
        })
    }

    /// Nearest first.
    fn above(&self, n: &TaskNode) -> Vec<&TaskNode> {
        let mut up = Vec::new();
        let mut cur = n.task.parent_id.as_deref();
        while let Some(p) = cur.and_then(|id| self.nodes.get(id)) {
            if up.len() > self.nodes.len() {
                break;
            }
            up.push(p);
            cur = p.task.parent_id.as_deref();
        }
        up
    }

    fn root<'n>(&'n self, n: &'n TaskNode) -> &'n TaskNode {
        self.above(n).last().copied().unwrap_or(n)
    }

    /// The task and everything under it.
    fn tree(&self, id: &str) -> Vec<&TaskNode> {
        let mut out = Vec::new();
        let mut stack = vec![id];
        let mut seen = HashSet::new();
        while let Some(cur) = stack.pop() {
            if let Some(n) = self.nodes.get(cur).filter(|_| seen.insert(cur)) {
                out.push(n);
                stack.extend(self.kids.get(cur).into_iter().flatten().map(String::as_str));
            }
        }
        out
    }

    fn runs_of(&self, id: &str) -> &[Run] {
        self.runs.get(id).map_or(&[], Vec::as_slice)
    }

    fn at_work_on(&self, id: &str) -> bool {
        self.runs_of(id).iter().any(at_work) || (self.out.checking)(id)
    }

    /// A card about the task or its subtree, or a question an agent above asked: the person has
    /// been told something, and answering comes first.
    fn has_card(&self, n: &TaskNode, above: &[&TaskNode]) -> bool {
        self.tree(&n.task.id)
            .iter()
            .any(|t| self.cards.contains_key(&t.task.id))
            || above.iter().any(|p| {
                self.cards
                    .get(&p.task.id)
                    .is_some_and(|cs| cs.iter().any(|a| a.run_id.is_some()))
            })
    }

    fn why(&self, n: &TaskNode) -> Result<Option<(Why, bool)>, CaptainError> {
        let t = &n.task;
        if t.phase == TaskPhase::Draft {
            return self.not_planned(n);
        }
        if t.archived_at.is_some() || t.phase != TaskPhase::Approved || t.is_option || finished(n) {
            return Ok(None);
        }
        let above = self.above(n);
        let on_hold = |p: &&TaskNode| {
            p.task.archived_at.is_some()
                || p.task.phase != TaskPhase::Approved
                || p.task.intent == TaskIntent::Blocked
                || finished(p)
        };
        let leader_at_work = |p: &TaskNode| {
            self.runs_of(&p.task.id)
                .iter()
                .any(|r| r.role == RunRole::Leader && at_work(r))
        };
        if above.iter().any(on_hold)
            || (self.out.preparing)(&t.id)
            || above.iter().any(|p| (self.out.preparing)(&p.task.id))
            || self.at_work_on(&t.id)
            || above.iter().any(|p| leader_at_work(p))
            || self.has_card(n, &above)
        {
            return Ok(None);
        }
        if t.intent == TaskIntent::Blocked {
            return self.blocked(n);
        }
        if let Some(full) = self.holding_trial(&t.id)? {
            // Not ready: a pick would not bring it on yet. A main task nobody planned is the
            // person's to start.
            let held = full.trial.state == TrialState::Done
                && n.ready
                && (t.parent_id.is_some() || self.c.approved_from_draft(&t.id)?);
            let passed = full
                .variants
                .iter()
                .any(|v| v.verdict == Some(VerdictResult::Pass));
            let trial = full.trial.id;
            return Ok(held.then_some((Why::NotPicked { trial, passed }, false)));
        }
        let kids: Vec<&TaskNode> = self
            .kids
            .get(&t.id)
            .into_iter()
            .flatten()
            .filter_map(|k| self.nodes.get(k))
            .collect();
        // It waits for them, and each answers for itself. Slow: the person may be writing them.
        let mut left: Vec<&TaskNode> = kids.iter().copied().filter(|k| !finished(k)).collect();
        if !left.is_empty() {
            left.retain(|k| !k.task.is_option);
            let forgotten = !left.is_empty()
                && left.iter().all(|k| k.task.phase == TaskPhase::Draft)
                && self.tree_is_quiet(n);
            left.sort_by(|a, b| a.task.ord.total_cmp(&b.task.ord));
            let titles = left.iter().map(|k| k.task.title.clone()).collect();
            return Ok(forgotten.then_some((Why::OnlyDrafts(titles), true)));
        }
        if t.intent == TaskIntent::Verify {
            let by_person = self.last_set(&t.id)?.is_some_and(|(who, _)| who == "user");
            return Ok(self.out.auto_verify.then_some((Why::NotChecked, by_person)));
        }
        if !kids.is_empty() {
            // The person reopened it: they are about to say what is missing.
            let by_person = self.last_set(&t.id)?.is_some_and(|(who, _)| who == "user")
                && self.reopened(&t.id)?;
            // Without automatic checks, verifying is theirs too.
            let ours = self.out.auto_verify && !by_person;
            if !ours {
                return Ok(None);
            }
            let why = self.not_passed(n, &kids)?;
            return Ok(Some((why.unwrap_or(Why::NotHandedOver), false)));
        }
        self.leaf(n)
    }

    /// A main task whose leader ended by itself while it wrote the plan. A review the person closed
    /// since is an answer; one they sent back went to Captain, which may be working on it.
    fn not_planned(&self, n: &TaskNode) -> Result<Option<(Why, bool)>, CaptainError> {
        let t = &n.task;
        let theirs = t.archived_at.is_some()
            || t.parent_id.is_some()
            || t.is_option
            || t.intent == TaskIntent::Blocked
            || finished(n);
        if theirs || (self.out.preparing)(&t.id) || !self.tree_is_quiet(n) {
            return Ok(None);
        }
        let Some(run) = last_planner(self.c, &t.id)?
            .filter(|r| !r.state.is_live() && r.state != RunState::Killed)
        else {
            return Ok(None);
        };
        let ended = run.ended_at.as_ref().unwrap_or(&run.created_at);
        let since = self
            .last_review(&t.id)?
            .filter(|a| a.answered_at.as_ref().unwrap_or(&a.created_at) > ended);
        if since
            .as_ref()
            .is_some_and(|a| a.state == AskState::Dismissed)
        {
            return Ok(None);
        }
        Ok(Some((Why::NotPlanned(run.id), since.is_some())))
    }

    fn last_review(&self, task: &str) -> Result<Option<Ask>, CaptainError> {
        let asks = self.c.ask_all(&AskListParams {
            task_id: Some(task.to_owned()),
            ..AskListParams::default()
        })?;
        Ok(asks
            .into_iter()
            .filter(|a| a.kind == AskKind::PlanReview)
            .max_by(|a, b| a.created_at.cmp(&b.created_at)))
    }

    /// The check of a task that failed after its last subtask was finished.
    fn not_passed(&self, n: &TaskNode, kids: &[&TaskNode]) -> Result<Option<Why>, CaptainError> {
        let Some(last) = self
            .c
            .verdict_list(&n.task.id)?
            .into_iter()
            .max_by(|a, b| a.created_at.cmp(&b.created_at))
        else {
            return Ok(None);
        };
        let stale = kids.iter().any(|k| k.task.updated_at > last.created_at);
        if stale || last.result == VerdictResult::Pass {
            return Ok(None);
        }
        let leader = self
            .runs_of(&n.task.id)
            .iter()
            .find(|r| r.role == RunRole::Leader)
            .map(|r| r.id.clone());
        let words: Vec<&str> = last.summary.split_whitespace().collect();
        let said = words.join(" ");
        Ok(Some(Why::NotPassed { leader, said }))
    }

    /// A subtask an agent set blocked. On a main task the person was told at once.
    fn blocked(&self, n: &TaskNode) -> Result<Option<(Why, bool)>, CaptainError> {
        let t = &n.task;
        if t.parent_id.is_none() || self.kids.contains_key(&t.id) || !self.tree_is_quiet(n) {
            return Ok(None);
        }
        let by_agent = self
            .last_set(&t.id)?
            .is_some_and(|(who, _)| who.starts_with("run:"));
        // Stopped by someone since: on purpose.
        let last = last_worker(self.c, &t.id)?.filter(|r| by_agent && r.state != RunState::Killed);
        // Words for an agent that ended reach nobody; that card lets it go on.
        Ok(last.map(|r| {
            let why = if r.state.is_live() {
                Why::Blocked(r.id)
            } else {
                Why::Ended(r.id)
            };
            (why, true)
        }))
    }

    /// The trial that keeps the scheduler from the task (`trial_active_for_task`), unless a worker
    /// was started on it since: then nobody waits for a pick.
    fn holding_trial(&self, task: &str) -> Result<Option<TrialFull>, CaptainError> {
        if !self.c.trial_active_for_task(task)? {
            return Ok(None);
        }
        let trials = self.c.trials_of_task(task)?;
        let of = |s: TrialState| trials.iter().find(|x| x.trial.state == s);
        let Some(full) = of(TrialState::Running).or_else(|| of(TrialState::Done)) else {
            return Ok(None);
        };
        let since =
            last_worker(self.c, task)?.is_some_and(|r| r.created_at > full.trial.created_at);
        Ok((full.trial.state == TrialState::Running || !since).then(|| full.clone()))
    }

    /// A task without subtasks that is still to be done.
    fn leaf(&self, n: &TaskNode) -> Result<Option<(Why, bool)>, CaptainError> {
        let t = &n.task;
        let subtask = t.parent_id.is_some();
        // A leader that only planned it does not work on it (Y2).
        if let Some(r) = self
            .runs_of(&t.id)
            .iter()
            .find(|r| r.role == RunRole::Worker && r.trial_id.is_none())
        {
            if r.state != RunState::Idle {
                return Ok(Some((Why::Waiting(r.id.clone()), false)));
            }
            // A main task's idle worker is a conversation, or worker_handover.rs has asked.
            let quiet = subtask && !(self.out.background)(&r.id) && self.tree_is_quiet(n);
            return Ok(quiet.then(|| (Why::Quiet(r.id.clone()), true)));
        }
        if self.out.startable.contains(&t.id) {
            return Ok(self.out.room.then_some((Why::NotStarted, false)));
        }
        let Some(last) = last_worker(self.c, &t.id)? else {
            let trials = self.c.trial_list(&TrialListParams {
                task_id: Some(t.id.clone()),
                ..TrialListParams::default()
            })?;
            let picked = trials
                .first()
                .is_some_and(|x| x.trial.state == TrialState::Picked);
            if picked {
                return Ok((!self.reopened(&t.id)?).then_some((Why::NotAdopted, false)));
            }
            // Not ready: it waits for another task. A main task nobody planned is the person's to
            // start.
            let waits = !n.ready && self.runs_of(&t.id).is_empty();
            let starts_itself = subtask || self.c.approved_from_draft(&t.id)?;
            return Ok((!waits && starts_itself).then_some((Why::NotStarted, false)));
        };
        if !n.ready && self.runs_of(&t.id).is_empty() {
            return Ok(None);
        }
        // The daemon stopped between queueing it and starting it (D3).
        if last.last_signal.as_deref() == Some(NEVER_STARTED) {
            return Ok(Some((Why::NotStarted, false)));
        }
        // Stopped by someone, not ended by itself: on purpose, unless a leader stopped it and then
        // did nothing more.
        let led = self.above(n).iter().any(|p| {
            self.runs_of(&p.task.id)
                .iter()
                .any(|r| r.role == RunRole::Leader)
        });
        let restarted = || self.c.reopened_since_run(&t.id, &last.id);
        if last.state == RunState::Killed && !led && !restarted()? {
            return Ok(None);
        }
        if !subtask {
            let ended = last.ended_at.as_ref().unwrap_or(&last.created_at);
            let set_since = self
                .last_set(&t.id)?
                .is_some_and(|(who, at)| who == "user" && at > *ended);
            if set_since || self.person_spoke(&t.id, &last.id)? {
                return Ok(None);
            }
        }
        Ok(Some((Why::Ended(last.id), false)))
    }

    fn tree_is_quiet(&self, n: &TaskNode) -> bool {
        self.tree(&self.root(n).task.id).iter().all(|t| {
            let id = &t.task.id;
            !self.at_work_on(id) && !self.cards.contains_key(id) && !self.out.startable.contains(id)
        })
    }

    fn intents(&self, task: &str) -> Result<Vec<(String, String, String)>, CaptainError> {
        let events = self.c.read_events(&ReadEventsParams {
            limit: Some(10_000),
            entity: Some("task".into()),
            entity_id: Some(task.to_owned()),
            ..ReadEventsParams::default()
        })?;
        Ok(events
            .into_iter()
            .filter(|e| e.kind == "task.updated")
            .filter_map(|e| {
                let side = |s: &str| {
                    let v = e.payload.get(s)?.get("intent")?.as_str()?;
                    Some(v.to_owned())
                };
                let (before, after) = (side("before")?, side("after")?);
                (before != after).then(|| (e.actor.clone(), e.ts.clone(), before))
            })
            .collect())
    }

    /// Who last set the task's status, and when.
    fn last_set(&self, task: &str) -> Result<Option<(String, String)>, CaptainError> {
        Ok(self.intents(task)?.pop().map(|(who, at, _)| (who, at)))
    }

    /// Whether its last status change took it back from finished.
    fn reopened(&self, task: &str) -> Result<bool, CaptainError> {
        Ok(self
            .intents(task)?
            .pop()
            .is_some_and(|(_, _, before)| matches!(before.as_str(), "done" | "cancelled")))
    }

    /// Whether the person said something to `run` in its terminal or by message.
    fn person_spoke(&self, task: &str, run: &str) -> Result<bool, CaptainError> {
        let mark = format!("{TYPED_MARK} worker {run} ");
        let past = self.c.task_past(task)?;
        Ok(past
            .iter()
            .any(|i| i.kind == "task.logged" && i.text.contains(&mark)))
    }

    fn moved(&self, n: &TaskNode) -> Result<String, CaptainError> {
        let mut at = n.task.updated_at.clone();
        let mut see = |s: Option<&String>| {
            if let Some(s) = s.filter(|s| **s > at) {
                at.clone_from(s);
            }
        };
        let last = last_worker(self.c, &n.task.id)?;
        let planner = last_planner(self.c, &n.task.id)?;
        if planner.is_some() {
            see(self
                .last_review(&n.task.id)?
                .and_then(|a| a.answered_at)
                .as_ref());
        }
        let runs = self.runs_of(&n.task.id).iter();
        for r in runs.chain(&last).chain(&planner) {
            see(Some(&r.created_at));
            see(r.ended_at.as_ref());
            see(r.last_signal_at.as_ref());
        }
        let trials = self.c.trials_of_task(&n.task.id)?;
        for t in &trials {
            see(t.trial.ended_at.as_ref());
        }
        for k in self.kids.get(&n.task.id).into_iter().flatten() {
            see(self.nodes.get(k).map(|k| &k.task.updated_at));
        }
        Ok(at)
    }
}

#[cfg(test)]
#[path = "stalled_tests.rs"]
mod tests;
