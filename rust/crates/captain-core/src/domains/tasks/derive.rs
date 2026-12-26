//! Derived task fields (§5.2): display state, readiness, badges, batches and the critical path.
//! Pure functions over rows, as `derive.ts`.

use std::collections::{HashMap, HashSet};

use crate::model::{
    DisplayState, RunRole, RunState, Size, Task, TaskBadges, TaskDep, TaskIntent, TaskNode,
    TaskPhase, VerdictBrief,
};

/// The slice of a run that display state depends on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunBrief {
    pub id: String,
    pub state: RunState,
    pub role: RunRole,
}

#[derive(Debug, Clone, Default)]
pub struct DeriveInput {
    pub tasks: Vec<Task>,
    pub deps: Vec<TaskDep>,
    /// The task's current run: its newest run other than verifier runs.
    pub current_run: HashMap<String, RunBrief>,
    /// Open asks routed to the user, per task.
    pub user_asks: HashMap<String, i64>,
    /// Summed run cost per task (its own runs only): (usd, any estimate).
    pub run_cost: HashMap<String, (f64, bool)>,
    /// Newest verdict per task.
    pub verdicts: HashMap<String, VerdictBrief>,
}

/// States that mean the run needs a person, shown as failed.
fn run_is_failed(r: Option<&RunBrief>) -> bool {
    r.is_some_and(|r| {
        matches!(
            r.state,
            RunState::Errored | RunState::Stuck | RunState::Interrupted
        )
    })
}

fn run_is_active(r: Option<&RunBrief>) -> bool {
    r.is_some_and(|r| !run_is_failed(Some(r)) && (r.state == RunState::Queued || r.state.is_live()))
}

/// Display state (§5.2): derived, never stored. Precedence: archived, draft, the task's own final
/// intent, then its current run (unless it idles on a blocked task), then the remaining intents, then readiness.
#[must_use]
pub fn display_state_of(task: &Task, run: Option<&RunBrief>, ready: bool) -> DisplayState {
    if task.archived_at.is_some() {
        return DisplayState::Archived;
    }
    if task.phase == TaskPhase::Draft {
        return DisplayState::Draft;
    }
    match task.intent {
        TaskIntent::Done => return DisplayState::Done,
        TaskIntent::Cancelled => return DisplayState::Cancelled,
        _ => {}
    }
    if run_is_failed(run) {
        return DisplayState::Failed;
    }
    // A worker that gave up sits idle at its prompt; "running" would hide that the task is stuck.
    let gave_up =
        task.intent == TaskIntent::Blocked && run.is_some_and(|r| r.state == RunState::Idle);
    if run_is_active(run) && !gave_up {
        return DisplayState::Running;
    }
    match task.intent {
        TaskIntent::Blocked => DisplayState::Blocked,
        TaskIntent::Verify => DisplayState::Verify,
        _ if ready => DisplayState::Ready,
        _ => DisplayState::Todo,
    }
}

struct Blocker<'a> {
    id: &'a str,
    /// Its PR has to be merged first.
    unmerged: bool,
}

struct Deriver<'a> {
    input: &'a DeriveInput,
    by_id: HashMap<&'a str, &'a Task>,
    children: HashMap<&'a str, Vec<&'a Task>>,
    /// Without those that handed on what is needed of them.
    blockers: HashMap<&'a str, Vec<Blocker<'a>>>,
    held_back: HashMap<&'a str, bool>,
    positions: SchedulePositions,
    out: HashMap<String, TaskNode>,
}

impl<'a> Deriver<'a> {
    /// Cancelled, or left undone in a part that was: nothing in it starts any more, and what
    /// waited for it in another part stood still for good (exploratory TQ81, 12/24).
    fn is_given_up(&self, t: &Task) -> bool {
        let (mut at, mut seen) = (Some(t), HashSet::new());
        while let Some(x) = at.filter(|x| seen.insert(x.id.as_str())) {
            if x.intent == TaskIntent::Cancelled {
                return true;
            }
            at = x
                .parent_id
                .as_deref()
                .and_then(|p| self.by_id.get(p).copied());
        }
        false
    }

    /// Whether the task or an ancestor still waits on a blocker, or an ancestor is over or paused.
    fn is_held_back(&mut self, t: &'a Task, seen: &mut HashSet<&'a str>) -> bool {
        if let Some(&known) = self.held_back.get(t.id.as_str()) {
            return known;
        }
        if !seen.insert(t.id.as_str()) {
            return true;
        }
        // A cancelled or archived blocker will never be done: its dependents go on without it
        // (#670, exploratory W2), as the batches already do.
        let waits = self.blockers.get(t.id.as_str()).is_some_and(|bs| {
            bs.iter().any(|b| {
                b.unmerged
                    || !self.by_id.get(b.id).is_some_and(|x| {
                        x.archived_at.is_some()
                            || x.intent == TaskIntent::Done
                            || self.is_given_up(x)
                    })
            })
        });
        let parent = t
            .parent_id
            .as_deref()
            .and_then(|p| self.by_id.get(p).copied());
        let held = waits
            || parent
                // A blocked parent is a paused subtree (#663): its leaves wait with it.
                .is_some_and(|p| {
                    // Open work reopens a done task above it, so what is open under one was left
                    // there: the person ended the tree early (exploratory TQ49, 12/23).
                    matches!(
                        p.intent,
                        TaskIntent::Cancelled | TaskIntent::Blocked | TaskIntent::Done
                    ) || self.is_held_back(p, seen)
                });
        self.held_back.insert(t.id.as_str(), held);
        held
    }

    fn visible_kids(&self, t: &Task) -> Vec<&'a Task> {
        self.children
            .get(t.id.as_str())
            .map(|ks| {
                ks.iter()
                    .copied()
                    .filter(|c| t.archived_at.is_some() || c.archived_at.is_none())
                    .collect()
            })
            .unwrap_or_default()
    }

    fn visit(&mut self, t: &'a Task) -> TaskNode {
        if let Some(n) = self.out.get(&t.id) {
            return n.clone();
        }
        let kids = self.visible_kids(t);
        let run = self.input.current_run.get(&t.id);
        let ready = t.phase == TaskPhase::Approved
            && t.archived_at.is_none()
            && t.intent == TaskIntent::Todo
            && kids.is_empty()
            && !self.is_held_back(t, &mut HashSet::new())
            && !run_is_active(run);
        // Without subtasks nobody works while its leader sits at its prompt; "running" would hide
        // that. The run still counts against `ready`: the person started that leader.
        let shown = run.filter(|r| {
            !(kids.is_empty() && r.role == RunRole::Leader && r.state == RunState::Idle)
        });
        let display_state = display_state_of(t, shown, ready);
        let cost = self.input.run_cost.get(&t.id).copied();
        let mut badges = TaskBadges {
            total: 0,
            done: 0,
            running: 0,
            failed: 0,
            asks_for_user: self.input.user_asks.get(&t.id).copied().unwrap_or(0),
            cost_usd: cost.map_or(0.0, |c| c.0),
            cost_is_estimate: cost.is_some_and(|c| c.1),
            own_cost_usd: cost.map_or(0.0, |c| c.0),
        };
        for k in &kids {
            let n = self.visit(k);
            // An option node is a choice, not work: only its subtasks count.
            badges.total += i64::from(!n.task.is_option) + n.badges.total;
            badges.done += i64::from(n.task.intent == TaskIntent::Done) + n.badges.done;
            badges.running +=
                i64::from(n.display_state == DisplayState::Running) + n.badges.running;
            badges.failed += i64::from(n.display_state == DisplayState::Failed) + n.badges.failed;
            badges.asks_for_user += n.badges.asks_for_user;
        }
        // Cost counts archived children too: hiding a subtree does not refund what it spent.
        let all_kids = self
            .children
            .get(t.id.as_str())
            .cloned()
            .unwrap_or_default();
        for k in all_kids {
            let n = self.visit(k);
            badges.cost_usd += n.badges.cost_usd;
            badges.cost_is_estimate |= n.badges.cost_is_estimate;
        }
        let node = TaskNode {
            task: t.clone(),
            display_state,
            ready,
            wave: self.positions.wave.get(&t.id).copied(),
            on_critical_path: self.positions.critical.contains(&t.id),
            current_run_id: run.map(|r| r.id.clone()),
            child_count: i64::try_from(kids.len()).unwrap_or(i64::MAX),
            badges,
            verdict: self.input.verdicts.get(&t.id).cloned(),
        };
        self.out.insert(t.id.clone(), node.clone());
        node
    }
}

/// Derived fields for every task in one pass: children are indexed once and badges are summed
/// bottom-up, so the whole tree costs O(tasks + deps).
///
/// - ready: approved, not archived, intent todo, a leaf (no unarchived children), every blocker of
///   it and of its ancestors done, cancelled or archived (and merged, where that is waited for), or what it needs of it handed on, no ancestor done, cancelled or
///   blocked, and no active run.
/// - badges count descendants (not the task itself), skipping archived ones unless the task is
///   archived too; asksForUser also counts the task's own asks.
#[must_use]
pub fn derive_nodes(input: &DeriveInput) -> HashMap<String, TaskNode> {
    let by_id: HashMap<&str, &Task> = input.tasks.iter().map(|t| (t.id.as_str(), t)).collect();
    let mut children: HashMap<&str, Vec<&Task>> = HashMap::new();
    for t in &input.tasks {
        if let Some(p) = t.parent_id.as_deref().filter(|p| by_id.contains_key(p)) {
            children.entry(p).or_default().push(t);
        }
    }
    let mut blockers: HashMap<&str, Vec<Blocker<'_>>> = HashMap::new();
    for d in &input.deps {
        let unmerged = d.until_merged == Some(true);
        if d.handed_on == Some(true) && !unmerged {
            continue;
        }
        let id = d.blocker_id.as_str();
        let waits = blockers.entry(d.blocked_id.as_str()).or_default();
        waits.push(Blocker { id, unmerged });
    }
    let mut d = Deriver {
        input,
        by_id,
        children,
        blockers,
        held_back: HashMap::new(),
        positions: schedule_positions(&input.tasks, &input.deps),
        out: HashMap::new(),
    };
    for t in &input.tasks {
        d.visit(t);
    }
    d.out
}

/// Plan-time weight of a task (§5.2): S/M/L = 1/2/3; an unsized task counts as M.
fn size_weight(t: &Task) -> i64 {
    match t.size {
        Some(Size::S) => 1,
        Some(Size::M) | None => 2,
        Some(Size::L) => 3,
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SchedulePositions {
    /// Batch (§13), 0-based; absent for archived or cancelled tasks and anything in a cycle.
    pub wave: HashMap<String, i64>,
    /// Tasks on the remaining critical path of their top-level tree.
    pub critical: HashSet<String>,
}

struct Graph<'a> {
    live: HashMap<&'a str, &'a Task>,
    /// Live tasks in input order.
    order: Vec<&'a Task>,
    children: HashMap<&'a str, Vec<&'a Task>>,
    blockers: HashMap<&'a str, Vec<&'a Task>>,
}

struct Timeline<'g, 'a> {
    g: &'g Graph<'a>,
    weight: fn(&Task) -> i64,
    memo: HashMap<(bool, &'a str), Option<i64>>,
    in_progress: HashSet<(bool, &'a str)>,
}

impl<'a> Timeline<'_, 'a> {
    fn memoized(
        &mut self,
        key: (bool, &'a str),
        compute: impl FnOnce(&mut Self) -> Option<i64>,
    ) -> Option<i64> {
        if let Some(v) = self.memo.get(&key) {
            return *v;
        }
        // Re-entering a value still being computed means a cycle: everything on the stack waits.
        if !self.in_progress.insert(key) {
            return None;
        }
        let v = compute(self);
        self.in_progress.remove(&key);
        self.memo.insert(key, v);
        v
    }

    /// None: the task sits in, or waits on, a cycle.
    fn start(&mut self, t: &'a Task) -> Option<i64> {
        self.memoized((false, t.id.as_str()), |s| {
            let mut m = 0;
            if let Some(parent) = t
                .parent_id
                .as_deref()
                .and_then(|p| s.g.live.get(p).copied())
            {
                m = m.max(s.start(parent)?);
            }
            let bs = s.g.blockers.get(t.id.as_str()).cloned().unwrap_or_default();
            for b in bs {
                m = m.max(s.finish(b)?);
            }
            Some(m)
        })
    }

    fn finish(&mut self, t: &'a Task) -> Option<i64> {
        self.memoized((true, t.id.as_str()), |s| {
            let start = s.start(t)?;
            let kids = s.g.children.get(t.id.as_str()).cloned().unwrap_or_default();
            if kids.is_empty() {
                return Some(start + (s.weight)(t));
            }
            let mut m = start;
            for k in kids {
                m = m.max(s.finish(k)?);
            }
            Some(m)
        })
    }
}

struct Explain<'t, 'g, 'a> {
    tl: Timeline<'g, 'a>,
    critical: &'t mut HashSet<String>,
}

impl<'a> Explain<'_, '_, 'a> {
    fn explain_start(&mut self, t: &'a Task) {
        let start = self.tl.start(t);
        if start.is_none() || start == Some(0) {
            return;
        }
        // A blocker says more than "the parent started then", so it wins a tie.
        let bs = self
            .tl
            .g
            .blockers
            .get(t.id.as_str())
            .cloned()
            .unwrap_or_default();
        for b in bs {
            if self.tl.finish(b) == start {
                self.explain_finish(b);
                return;
            }
        }
        if let Some(parent) = t
            .parent_id
            .as_deref()
            .and_then(|p| self.tl.g.live.get(p).copied())
        {
            self.explain_start(parent);
        }
    }

    fn explain_finish(&mut self, t: &'a Task) {
        if !self.critical.insert(t.id.clone()) {
            return;
        }
        let finish = self.tl.finish(t);
        let kids = self
            .tl
            .g
            .children
            .get(t.id.as_str())
            .cloned()
            .unwrap_or_default();
        let mut kid = None;
        for c in kids {
            if self.tl.finish(c) == finish {
                kid = Some(c);
                break;
            }
        }
        match kid {
            Some(k) if finish != self.tl.start(t) => self.explain_finish(k),
            _ => self.explain_start(t),
        }
    }
}

/// Batches and critical path over the dependency graph (§5.2, §13). A task starts no earlier than
/// its parent starts and no earlier than each of its blockers finishes; a parent finishes when its
/// last child does. With unit weight per leaf the recurrence gives the batch, with size weights
/// the time line whose longest chain is the critical path.
///
/// Done tasks keep their batch but weigh 0 on the critical path. Archived and cancelled tasks drop
/// out. Tasks in a cycle of tree and dependency edges, and everything waiting on them, get no
/// batch and are never critical.
#[must_use]
pub fn schedule_positions(tasks: &[Task], deps: &[TaskDep]) -> SchedulePositions {
    let order: Vec<&Task> = tasks
        .iter()
        .filter(|t| t.archived_at.is_none() && t.intent != TaskIntent::Cancelled)
        .collect();
    let live: HashMap<&str, &Task> = order.iter().map(|t| (t.id.as_str(), *t)).collect();
    let mut children: HashMap<&str, Vec<&Task>> = HashMap::new();
    for t in &order {
        if let Some(p) = t.parent_id.as_deref().filter(|p| live.contains_key(p)) {
            children.entry(p).or_default().push(t);
        }
    }
    let mut blockers: HashMap<&str, Vec<&Task>> = HashMap::new();
    for d in deps {
        if let (Some(b), true) = (
            live.get(d.blocker_id.as_str()),
            live.contains_key(d.blocked_id.as_str()),
        ) {
            blockers.entry(d.blocked_id.as_str()).or_default().push(b);
        }
    }
    let g = Graph {
        live,
        order,
        children,
        blockers,
    };
    let timeline = |weight: fn(&Task) -> i64| Timeline {
        g: &g,
        weight,
        memo: HashMap::new(),
        in_progress: HashSet::new(),
    };

    let mut batches = timeline(|_| 1);
    let mut wave = HashMap::new();
    for t in &g.order {
        if let Some(s) = batches.start(t) {
            wave.insert(t.id.clone(), s);
        }
    }

    let mut critical = HashSet::new();
    let mut ex = Explain {
        tl: timeline(|t| {
            if t.intent == TaskIntent::Done {
                0
            } else {
                size_weight(t)
            }
        }),
        critical: &mut critical,
    };
    for t in &g.order {
        if t.parent_id
            .as_deref()
            .is_some_and(|p| g.live.contains_key(p))
        {
            continue;
        }
        if ex.tl.finish(t).is_some_and(|f| f > 0) {
            ex.explain_finish(t);
        }
    }
    SchedulePositions { wave, critical }
}

/// Tasks that can never start because a dependency deadlocks with the tree: they sit in, or wait
/// on, a cycle of tree and dependency edges (§5.2). Archived and cancelled tasks are left out.
#[must_use]
pub fn deadlocked(tasks: &[Task], deps: &[TaskDep]) -> Vec<String> {
    let SchedulePositions { wave, .. } = schedule_positions(tasks, deps);
    tasks
        .iter()
        .filter(|t| {
            t.archived_at.is_none()
                && t.intent != TaskIntent::Cancelled
                && !wave.contains_key(&t.id)
        })
        .map(|t| t.id.clone())
        .collect()
}
