//! The next step of a task, from what is known about it now: what is to be done, what it waits for,
//! or that nothing moves it. Every task has an answer at any time, so a missed event loses nothing:
//! asking again gives the step again. It only answers. Many places still act on their own rules,
//! each for its own case, and most of the 12/22 exploratory finds (Y2, G8, X3) were a case none of
//! them had; `stalled.rs` finds a step that nobody takes.
//!
//! Not here: a tree's leader (`leaders.rs`) and delivery (`git/ship.rs`), which needs git.

use std::collections::{HashMap, HashSet};

use captain_core::domains::runs::RunListParams;
use captain_core::domains::tasks::TaskNodes;
use captain_core::domains::trials::{TrialFull, TrialListParams};
use captain_core::{
    Ask, AskKind, AskListParams, AskState, Core, ReadEventsParams, Run, RunRole, RunState,
    TaskIntent, TaskNode, TaskPhase, TrialState, VerdictResult,
};
use captain_protocol::CaptainError;

use super::stalled::Why;
use super::watchdog::is_ours;
use crate::domains::policies::typed_input::TYPED_MARK;
use crate::domains::runs::service::STOPPED_BY_PERSON;
use crate::domains::runs::service::early_exit::never_worked;

/// How `runs` marks a run that was queued when the daemon stopped (runs/service/recovery.rs).
pub(super) const NEVER_STARTED: &str = "reconciler:never_started";

/// The newest agent that did the task's work itself, in no eval.
pub(super) fn last_worker(c: &Core, task: &str) -> Result<Option<Run>, CaptainError> {
    last_run(c, task, |r| r.role == RunRole::Worker)
}

/// The agent that worked on the task before a person opened it again, or resumed it: it goes on in
/// its own conversation.
pub(in crate::domains) fn before_reopen(
    c: &Core,
    task: &str,
    role: RunRole,
) -> Result<Option<Run>, CaptainError> {
    let worked = |r: &Run| r.role == role && !never_worked(r);
    let mut last = last_run(c, task, worked)?;
    // The version picked from an eval is the task's work, unless an agent went on with it since. One
    // started anew was told neither that the work is there nor that it had passed.
    if role == RunRole::Worker
        && let Some(id) = c.task_get(task)?.task.task.picked_run_id
    {
        let picked = c.run_get(&id)?.run;
        last = last
            .filter(|r| r.created_at > picked.created_at)
            .or(Some(picked));
    }
    let Some(run) = last else {
        return Ok(None);
    };
    Ok(c.reopened_since_run(task, &run.id)?.then_some(run))
}

/// The newest leader of a task that is still a draft: it was to write the plan.
pub(in crate::domains) fn last_planner(c: &Core, task: &str) -> Result<Option<Run>, CaptainError> {
    if c.task_get(task)?.task.task.phase != TaskPhase::Draft {
        return Ok(None);
    }
    last_run(c, task, |r| r.role == RunRole::Leader)
}

/// A try to go on that never got a process, as when the agent's program is not there. It is no one's
/// stop, though its state is `killed`: the task stood still with nobody told (exploratory 12/25).
/// The agent before it is still the last one.
fn never_resumed(run: &Run) -> bool {
    run.resumed_from.is_some() && run.last_signal.as_deref() == Some("spawn_failed")
}

fn last_run(c: &Core, task: &str, of: impl Fn(&Run) -> bool) -> Result<Option<Run>, CaptainError> {
    let runs = c
        .run_list(&RunListParams {
            task_id: Some(task.to_owned()),
            limit: Some(200),
            ..RunListParams::default()
        })?
        .items;
    Ok(runs
        .into_iter()
        .filter(|r| of(r) && r.trial_id.is_none() && !never_resumed(r))
        .max_by(|a, b| a.created_at.cmp(&b.created_at).then(a.id.cmp(&b.id))))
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

/// What a task waits for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Wait {
    /// The person: a draft, a paused task, one they start, check or take up again themselves.
    Person,
    /// An answer to a card.
    Answer,
    /// A task above it that is paused, not approved, archived or finished.
    Above,
    /// An agent that is being started on it, or is to be started again later.
    Start,
    /// An agent at work on it or leading it, or one to talk to at its prompt.
    Agent,
    /// Its eval, which runs, or whose result is of no use yet.
    Trial,
    /// Its subtasks.
    Subtasks,
    /// The tasks it depends on.
    Tasks,
    /// A free place for one more agent.
    Room,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Next {
    /// Nothing is left to do: finished, archived, or one of several options.
    Settled,
    StartWorker,
    /// Its subtasks are finished: it goes to its check.
    HandOver,
    /// Start its check. `by_person`: they set it to verify, and may be judging it themselves.
    Check {
        by_person: bool,
    },
    Wait(Wait),
    /// No step follows by itself, and nobody was told. `slow`: an agent may be waiting on purpose.
    Stuck {
        why: Why,
        slow: bool,
    },
}

impl Next {
    const fn stuck(why: Why) -> Self {
        Self::Stuck { why, slow: false }
    }

    const fn stuck_slow(why: Why) -> Self {
        Self::Stuck { why, slow: true }
    }

    /// The step, when it is to be done now.
    fn or_wait(self, now: bool, wait: Wait) -> Self {
        if now { self } else { Self::Wait(wait) }
    }
}

pub(super) struct Look<'a> {
    c: &'a Core,
    out: &'a Outside<'a>,
    pub(super) nodes: TaskNodes,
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
    r.taken_over || in_a_turn(r)
}

const fn in_a_turn(r: &Run) -> bool {
    matches!(
        r.state,
        RunState::Queued | RunState::Starting | RunState::Working
    )
}

fn finished(n: &TaskNode) -> bool {
    matches!(n.task.intent, TaskIntent::Done | TaskIntent::Cancelled)
}

impl<'a> Look<'a> {
    pub(super) fn new(c: &'a Core, out: &'a Outside<'a>) -> Result<Self, CaptainError> {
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

    pub(super) fn root<'n>(&'n self, n: &'n TaskNode) -> &'n TaskNode {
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

    /// Whether an agent of the task itself is in a turn. One whose terminal the person has taken
    /// over sits at its prompt between their words, and holds up no check meanwhile: one that was
    /// lost went unnoticed for as long as they had it (Luke 12/24).
    pub(super) fn in_a_turn(&self, n: &TaskNode) -> bool {
        self.runs_of(&n.task.id).iter().any(in_a_turn)
    }

    fn at_work_on(&self, id: &str) -> bool {
        self.runs_of(id).iter().any(at_work) || (self.out.checking)(id)
    }

    /// Whether an agent is at work on the task or under it, a finished subtask included, or leads it
    /// or is about to.
    pub(super) fn busy(&self, n: &TaskNode) -> bool {
        let leads = |p: &&TaskNode| {
            let mut runs = self.runs_of(&p.task.id).iter();
            (self.out.preparing)(&p.task.id)
                || runs.any(|r| r.role == RunRole::Leader && at_work(r))
        };
        let under = self.tree(&n.task.id);
        under.iter().any(|t| self.at_work_on(&t.task.id)) || self.above(n).iter().any(leads)
    }

    /// A card about the task or its subtree, or a question an agent above asked: the person has
    /// been told something, and answering comes first.
    pub(super) fn has_card(&self, n: &TaskNode) -> bool {
        self.tree(&n.task.id)
            .iter()
            .any(|t| self.cards.contains_key(&t.task.id))
            || self.above(n).iter().any(|p| {
                self.cards
                    .get(&p.task.id)
                    .is_some_and(|cs| cs.iter().any(|a| a.run_id.is_some()))
            })
    }

    pub(super) fn next(&self, n: &TaskNode) -> Result<Next, CaptainError> {
        let t = &n.task;
        if t.archived_at.is_some() || t.is_option || finished(n) {
            return Ok(Next::Settled);
        }
        // A draft somebody worked on all the same is checked like any other task.
        if t.phase != TaskPhase::Approved && t.intent != TaskIntent::Verify {
            return self.not_planned(n);
        }
        let above = self.above(n);
        let on_hold = |p: &&TaskNode| {
            p.task.archived_at.is_some()
                || p.task.phase != TaskPhase::Approved
                || p.task.intent == TaskIntent::Blocked
                || finished(p)
        };
        if above.iter().any(on_hold) {
            return Ok(Next::Wait(Wait::Above));
        }
        if (self.out.preparing)(&t.id) {
            return Ok(Next::Wait(Wait::Start));
        }
        // A worker often still ends its turn when its task is handed over, and a leader hears that
        // its tree was: neither holds the check up.
        let counts = |r: &&Run| match t.intent {
            TaskIntent::Verify => r.role == RunRole::Verifier,
            _ => r.role != RunRole::Leader,
        };
        let own = self.runs_of(&t.id).iter().filter(counts).any(at_work);
        if own || (self.out.checking)(&t.id) {
            return Ok(Next::Wait(Wait::Agent));
        }
        let step = self.step(n)?;
        if matches!(step, Next::Stuck { .. }) {
            // Somebody may be about to get it going.
            if self.busy(n) {
                return Ok(Next::Wait(Wait::Agent));
            }
            if self.has_card(n) {
                return Ok(Next::Wait(Wait::Answer));
            }
        }
        Ok(step)
    }

    /// The step as the task's own state gives it.
    fn step(&self, n: &TaskNode) -> Result<Next, CaptainError> {
        let t = &n.task;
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
            if let Some(run) = self.waiting_variant(n, &full) {
                return Ok(Next::stuck_slow(Why::Quiet(run)));
            }
            let trial = full.trial.id;
            return Ok(Next::stuck(Why::NotPicked { trial, passed }).or_wait(held, Wait::Trial));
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
            return Ok(Next::stuck_slow(Why::OnlyDrafts(titles)).or_wait(forgotten, Wait::Subtasks));
        }
        if t.intent == TaskIntent::Verify {
            let by_person = self.last_set(&t.id)?.is_some_and(|(who, _)| who == "user");
            return Ok(Next::Check { by_person }.or_wait(self.out.auto_verify, Wait::Person));
        }
        if !kids.is_empty() {
            // The person reopened it: they are about to say what is missing. Once new work under it is
            // finished, they have.
            let by_person = self.last_set(&t.id)?.is_some_and(|(who, _)| who == "user")
                && self.reopened(&t.id)?
                && !self.c.news_since_last_status(&t.id)?;
            // Without automatic checks, verifying is theirs too.
            let ours = self.out.auto_verify && !by_person;
            if !ours {
                return Ok(Next::Wait(Wait::Person));
            }
            return Ok(self
                .not_passed(n, &kids)?
                .map_or(Next::HandOver, Next::stuck));
        }
        self.leaf(n)
    }

    /// A draft is the person's, unless its leader ended by itself while it wrote the plan. A review
    /// the person closed since is an answer; one they sent back went to Captain, which may be
    /// working on it.
    fn not_planned(&self, n: &TaskNode) -> Result<Next, CaptainError> {
        let t = &n.task;
        let theirs = Next::Wait(Wait::Person);
        if t.parent_id.is_some() || t.intent == TaskIntent::Blocked {
            return Ok(theirs);
        }
        if (self.out.preparing)(&t.id) {
            return Ok(Next::Wait(Wait::Start));
        }
        if !self.tree_is_quiet(n) {
            return Ok(theirs);
        }
        let Some(run) = last_planner(self.c, &t.id)?
            .filter(|r| !r.state.is_live() && r.state != RunState::Killed)
        else {
            return Ok(theirs);
        };
        let ended = run.ended_at.as_ref().unwrap_or(&run.created_at);
        let since = self
            .last_review(&t.id)?
            .filter(|a| a.answered_at.as_ref().unwrap_or(&a.created_at) > ended);
        Ok(match since {
            Some(a) if a.state == AskState::Dismissed => theirs,
            Some(_) => Next::stuck_slow(Why::NotPlanned(run.id)),
            None => Next::stuck(Why::NotPlanned(run.id)),
        })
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

    /// A task an agent set blocked. When a worker did it on a main task, the person was told at once.
    fn blocked(&self, n: &TaskNode) -> Result<Next, CaptainError> {
        let t = &n.task;
        if !self.tree_is_quiet(n) || !self.set_by_agent(&t.id)? {
            return Ok(Next::Wait(Wait::Person));
        }
        // Its leader set it, or it got subtasks since: they all wait with it.
        let last = last_worker(self.c, &t.id)?.filter(|_| !self.kids.contains_key(&t.id));
        let Some(last) = last else {
            return Ok(Next::stuck_slow(Why::HeldUp));
        };
        if t.parent_id.is_none() {
            return Ok(Next::Wait(Wait::Person));
        }
        // Stopped by the person since: on purpose, unless it was stopped to archive the tree, which
        // is back now (exploratory P62b, 12/23). A leader that stopped it told nobody (12/25).
        let by_person = last.last_signal.as_deref() == Some(STOPPED_BY_PERSON);
        if by_person && !self.c.reopened_since_run(&t.id, &last.id)? {
            return Ok(Next::Wait(Wait::Person));
        }
        // Words for an agent that ended reach nobody; that card lets it go on.
        Ok(Next::stuck_slow(if last.state.is_live() {
            Why::Blocked(last.id)
        } else {
            Why::Ended(last.id)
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

    /// The agent of a running trial that sits at its prompt while everyone in the tree is quiet: it
    /// asked its leader, which did nothing with it (exploratory test 12/23).
    fn waiting_variant(&self, n: &TaskNode, full: &TrialFull) -> Option<String> {
        if full.trial.state != TrialState::Running || !self.tree_is_quiet(n) {
            return None;
        }
        self.runs_of(&n.task.id)
            .iter()
            .find(|r| {
                r.role == RunRole::Worker
                    && full
                        .variants
                        .iter()
                        .any(|v| v.run_id.as_ref() == Some(&r.id))
                    && r.state == RunState::Idle
                    && !(self.out.background)(&r.id)
            })
            .map(|r| r.id.clone())
    }

    /// A task without subtasks that is still to be done.
    fn leaf(&self, n: &TaskNode) -> Result<Next, CaptainError> {
        let t = &n.task;
        let subtask = t.parent_id.is_some();
        // A leader that only planned it does not work on it (Y2).
        if let Some(r) = self
            .runs_of(&t.id)
            .iter()
            .find(|r| r.role == RunRole::Worker && r.trial_id.is_none())
        {
            if r.state != RunState::Idle {
                return Ok(Next::stuck(Why::Waiting(r.id.clone())));
            }
            // A main task's idle worker is a conversation, or worker_handover.rs has asked.
            let quiet = subtask && !(self.out.background)(&r.id) && self.tree_is_quiet(n);
            return Ok(Next::stuck_slow(Why::Quiet(r.id.clone())).or_wait(quiet, Wait::Agent));
        }
        if self.out.startable.contains(&t.id) {
            return Ok(Next::StartWorker.or_wait(self.out.room, Wait::Room));
        }
        let Some(last) = last_worker(self.c, &t.id)? else {
            let trials = self.c.trial_list(&TrialListParams {
                task_id: Some(t.id.clone()),
                ..TrialListParams::default()
            })?;
            let picked = trials.iter().any(|x| x.trial.state == TrialState::Picked);
            if picked {
                let ours = !self.reopened(&t.id)?;
                return Ok(Next::stuck(Why::NotAdopted).or_wait(ours, Wait::Person));
            }
            // Not ready: it waits for another task. A main task nobody planned is the person's to
            // start.
            if !n.ready && self.runs_of(&t.id).is_empty() {
                return Ok(Next::Wait(Wait::Tasks));
            }
            let starts_itself =
                subtask || self.c.approved_from_draft(&t.id)? || self.c.waited_for_merge(&t.id)?;
            // The scheduler would not start it by itself (`startable`).
            return Ok(Next::stuck(Why::NotStarted).or_wait(starts_itself, Wait::Person));
        };
        if !n.ready && self.runs_of(&t.id).is_empty() {
            return Ok(Next::Wait(Wait::Tasks));
        }
        // The daemon stopped between queueing it and starting it (D3).
        if last.last_signal.as_deref() == Some(NEVER_STARTED) {
            return Ok(Next::StartWorker);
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
            return Ok(Next::Wait(Wait::Person));
        }
        if !subtask {
            let ended = last.ended_at.as_ref().unwrap_or(&last.created_at);
            let set_since = self
                .last_set(&t.id)?
                .is_some_and(|(who, at)| who == "user" && at > *ended);
            if set_since || self.person_spoke(&t.id, &last.id)? {
                return Ok(Next::Wait(Wait::Person));
            }
        }
        Ok(Next::stuck(Why::Ended(last.id)))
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

    /// Whether an agent of the tree last set the task's status. The chat agent, `captain`, does it for
    /// the person.
    fn set_by_agent(&self, task: &str) -> Result<bool, CaptainError> {
        let last = self.last_set(task)?;
        Ok(last.is_some_and(|(who, _)| who.starts_with("run:")))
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

    /// When anything last happened to the task.
    pub(super) fn moved(&self, n: &TaskNode) -> Result<String, CaptainError> {
        let mut at = n.task.updated_at.clone();
        let mut see = |s: Option<&String>| {
            if let Some(s) = s.filter(|s| **s > at) {
                at.clone_from(s);
            }
        };
        let last = last_worker(self.c, &n.task.id)?;
        let planner = last_planner(self.c, &n.task.id)?;
        if planner.is_some() {
            let review = self.last_review(&n.task.id)?;
            see(review.and_then(|a| a.answered_at).as_ref());
        }
        let runs = self.runs_of(&n.task.id).iter();
        for r in runs.chain(&last).chain(&planner) {
            see(Some(&r.created_at));
            see(r.ended_at.as_ref());
            see(r.last_signal_at.as_ref());
        }
        // One the person asked for from the card may fail again, and changes nothing else.
        for v in &self.c.verdict_list(&n.task.id)? {
            see(Some(&v.created_at));
        }
        // An agent needs a moment to go on with an answer. The watchdog's own cards count for
        // themselves (`Watchdog::answered`).
        for a in &self.c.ask_all(&AskListParams {
            state: Some(AskState::Answered),
            task_id: Some(n.task.id.clone()),
            ..AskListParams::default()
        })? {
            see(a.answered_at.as_ref().filter(|_| !is_ours(a)));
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
