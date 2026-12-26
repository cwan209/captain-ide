//! The daemon's state as the pages read it: only the fields they draw, parsed leniently from the
//! results of `task.tree`, `run.list`, `ask.trees` and `captain.status` (already checked against
//! the snapshot). Ported from the TUI's `panel/model.rs` with the same names, so a page's spec in
//! the TUI reads the same here. No GPUI: Linux CI tests whatever reads it.

pub use captain_protocol::agent_log::unix_seconds;
use std::collections::{HashMap, HashSet};

use super::picks;
use crate::{t, tf};
use serde::Deserialize;

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Badges {
    pub done: u32,
    pub total: u32,
    pub running: u32,
    pub failed: u32,
    pub asks_for_user: u32,
    /// The whole subtree's spend; `own_cost_usd` is this node's runs alone.
    pub cost_usd: f64,
    pub own_cost_usd: f64,
    pub cost_is_estimate: bool,
}

/// A node's newest verdict, as `task.tree` gives it.
#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Verdict {
    pub stage: String,
    pub result: String,
    pub passed: Option<u32>,
    pub total: Option<u32>,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Dep {
    pub blocker_id: String,
    pub blocked_id: String,
    /// Done is not enough: true until the PR of the first is merged.
    pub until_merged: Option<bool>,
    /// The first goes on, but what the second needs of it is there.
    pub handed_on: Option<bool>,
}

#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Node {
    pub id: String,
    pub title: String,
    pub parent_id: Option<String>,
    pub display_state: String,
    pub intent: String,
    pub child_count: u32,
    pub badges: Badges,
    pub current_run_id: Option<String>,
    pub leader_run_id: Option<String>,
    pub picked_run_id: Option<String>,
    pub archived_at: Option<String>,
    pub is_option: bool,
    pub version: u64,
    pub phase: String,
    pub brief: String,
    pub acceptance: String,
    /// Brief or acceptance is only its start (`task.tree` with `maxText`); never save it back.
    pub text_cut: bool,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub size: Option<String>,
    pub reshaped: Vec<Reshaped>,
    pub verdict: Option<Verdict>,
    pub wave: Option<u32>,
    pub on_critical_path: bool,
    pub repo: Option<String>,
    pub no_repo: bool,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
}

impl Node {
    /// The tasks that were put into this one.
    pub fn taken_over(&self) -> impl Iterator<Item = &str> {
        let merged = self.reshaped.iter().filter(|r| r.how == "merged");
        merged.map(|r| r.task_id.as_str())
    }
}

/// How the leader changed the task's size while the work went on, and why (1.91.0).
#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Reshaped {
    pub how: String,
    /// The task it was split from, the one split off, or the one put into it; its title then.
    pub task_id: String,
    pub title: String,
    pub why: String,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Ask {
    pub id: String,
    pub task_id: Option<String>,
    pub run_id: Option<String>,
    pub kind: String,
    pub body: String,
    pub state: String,
    pub author: String,
    pub route_to: String,
    pub created_at: Option<String>,
    /// Answers the asker suggests (1.29.0): one button each.
    pub options: Vec<String>,
    /// The one it goes on with meanwhile (1.71.0): nothing waits for the answer.
    pub goes_on_with: Option<String>,
}

/// What the daemon writes when a worker stopped twice without handing its task over (#623).
pub const NO_HANDOVER: &str =
    " ended its turn twice without handing the task over or asking anything.";
/// The same when the worker set its task blocked itself.
pub const WORKER_BLOCKED: &str = " set the task blocked: it could not finish it.";

/// How the daemon starts a card about a pull request: `PR owner/repo#12: merged`.
pub const PR_NEWS: &str = "PR ";
pub const CI_PASSED: &str = "CI passed on ";

/// Such a card has only good news: nothing is asked of the person. One about an agent that had
/// ended may have several lines of news.
#[must_use]
pub fn is_pr_news(body: &str) -> bool {
    let good = |line: &str| {
        line.strip_prefix(PR_NEWS)
            .and_then(|l| l.split_once(": "))
            .is_some_and(|(key, what)| {
                key.contains('#')
                    && (what.starts_with(CI_PASSED) || ["merged", "opened"].contains(&what))
            })
    };
    body.starts_with(PR_NEWS) && body.lines().filter(|l| l.starts_with(PR_NEWS)).all(good)
}

impl Ask {
    /// A run that was working when captaind stopped and carried on after the restart (#592): the
    /// daemon still opens an ask for it, but the person has nothing to do. A run that did not come
    /// back, or lost its background work, still waits on them. So is good news of a pull request.
    #[must_use]
    pub fn is_note(&self) -> bool {
        self.kind == "interrupted"
            && self.body.contains(" was resumed as ")
            && !self.body.contains("background processes are gone")
            || self.kind == "event" && is_pr_news(&self.body)
    }

    /// The daemon's ask about a worker that set its task blocked, or stopped twice without handing
    /// it over (`scheduler/worker_handover.rs`).
    #[must_use]
    pub fn worker_stopped(&self) -> bool {
        self.body.contains(WORKER_BLOCKED) || self.body.contains(NO_HANDOVER)
    }
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct AskTree {
    pub root_id: String,
    pub title: String,
    pub asks: Vec<Ask>,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Run {
    pub id: String,
    pub task_id: Option<String>,
    pub state: String,
    pub role: String,
    pub model: String,
    /// `plan_check` for a verifier that reads a split rather than finished work.
    pub purpose: Option<String>,
    pub created_at: Option<String>,
    pub ended_at: Option<String>,
    /// The process's exit code once it ended; none while it runs or when it was killed by a signal.
    pub exit_code: Option<i64>,
    pub taken_over: bool,
    /// The run whose session this one carries on.
    pub resumed_from: Option<String>,
    /// Where it works: a worktree, or a no-repo tree's plain directory.
    pub cwd: String,
    pub cost_usd: Option<f64>,
    pub cost_is_estimate: bool,
    pub last_signal: Option<String>,
    pub last_signal_at: Option<String>,
    pub ctx_pct: Option<f64>,
    /// From the agent's own status (OSC 7501, protocol 1.27.0): idle, working, blocked, done, error.
    pub agent_status: Option<String>,
    /// Why it is blocked: permission, question or auth.
    pub agent_status_kind: Option<String>,
    /// What it works on right now, as its tools show it (protocol 1.59.0): coding, testing,
    /// debugging, reading.
    pub activity: Option<String>,
    /// Which version of an eval it works on.
    pub variant: Option<u32>,
}

impl Run {
    /// The person stopped it themselves (the daemon's `STOPPED_BY_PERSON`).
    #[must_use]
    pub fn stopped_by_person(&self) -> bool {
        self.last_signal.as_deref() == Some("person:stop")
    }

    /// Claude's own word that it is in a turn.
    #[must_use]
    pub fn reports_working(&self) -> bool {
        self.agent_status.as_deref() == Some("working")
    }

    /// In a turn, by its own word; by the run's state while it has said nothing.
    #[must_use]
    pub fn at_work(&self) -> bool {
        match self.agent_status.as_deref() {
            Some(s) => s == "working",
            None => matches!(self.state.as_str(), "working" | "starting"),
        }
    }
}

/// Captain's status line in the sidebar: its pane is a real terminal, with no room of its own for
/// the model or the last checkpoint (V2-RUST §4.3, T3).
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Captain {
    pub mode: String,
    pub pending_turns: u64,
    pub last_checkpoint_at: Option<String>,
    pub run: Option<CaptainRun>,
    /// Model trial spend over the last 24 hours (§21.6), from `trial.presets`, not captain.status.
    #[serde(skip)]
    pub trial_spent_usd: Option<f64>,
    /// Everything Captain's runs cost, from `run.cost` (desktop dogfood #600): its current run
    /// counts only its own spend, so after a daemon restart resumes the session it starts near 0.
    #[serde(skip)]
    pub spent: Option<Spent>,
}

#[derive(Debug, Clone, Copy, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Spent {
    pub usd: f64,
    pub is_estimate: bool,
}

impl Captain {
    /// What to show as Captain's cost: all its runs when known, else its current run's.
    #[must_use]
    pub fn cost(&self) -> Option<(f64, bool)> {
        self.spent
            .map(|s| (s.usd, s.is_estimate))
            .or_else(|| {
                let r = self.run.as_ref()?;
                Some((r.cost_usd?, r.cost_is_estimate))
            })
            .filter(|(c, _)| *c > 0.0)
    }
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct CaptainRun {
    pub state: String,
    pub model: String,
    pub ctx_pct: Option<f64>,
    /// What Captain has spent (§8.3: "Captain 的花费在聊天标题"); its pane has no title of its own.
    pub cost_usd: Option<f64>,
    pub cost_is_estimate: bool,
}

impl Captain {
    /// `captain 💤 · opus · ctx 40% · $1.25 · checkpoint 3 分钟前`, as the TS TUI's header had it.
    #[must_use]
    pub fn label(&self, now_s: i64) -> String {
        self.parts(now_s).join(" · ")
    }

    /// The label's parts, so a narrow pane breaks the line between them, never inside one.
    #[must_use]
    pub fn parts(&self, now_s: i64) -> Vec<String> {
        if self.mode == "off" || self.mode.is_empty() {
            return vec![t!("Quoll ⚫ 未启动", "Quoll ⚫ not started").into()];
        }
        let state = self.run.as_ref().map_or("", |r| r.state.as_str());
        let busy = state == "working" || state == "starting" || self.pending_turns > 0;
        let mut parts: Vec<String> = Vec::new();
        if let Some(r) = &self.run {
            if !r.model.is_empty() {
                parts.push(r.model.clone());
            }
            if let Some(p) = r.ctx_pct {
                parts.push(format!("ctx {}%", p.round()));
            }
        }
        if let Some((c, est)) = self.cost() {
            parts.push(usd(c, est));
        }
        if let Some(at) = self.last_checkpoint_at.as_deref().and_then(unix_seconds) {
            parts.push(format!("checkpoint {}", ago(now_s - at)));
        }
        parts.insert(0, format!("Quoll {}", if busy { "🔄" } else { "💤" }));
        if let Some(spent) = self.trial_spent_usd.filter(|s| *s > 0.0) {
            parts.push(tf!("评测 24h {}", "evals 24h {}", usd(spent, false)));
        }
        parts
    }
}

/// `$1.25`, `~$0.042` for an estimate: the TUI's cost format.
#[must_use]
pub fn usd(amount: f64, estimate: bool) -> String {
    let s = if amount >= 100.0 {
        format!("{amount:.0}")
    } else if amount >= 0.1 {
        format!("{amount:.2}")
    } else {
        format!("{amount:.3}")
    };
    format!("{}${s}", if estimate { "~" } else { "" })
}

/// "3 分钟前" from seconds elapsed.
#[must_use]
pub fn ago(s: i64) -> String {
    let s = s.max(0);
    match s {
        0..60 => t!("刚刚", "just now").into(),
        60..3600 => tf!("{} 分钟前", "{} min ago", s / 60),
        3600..86_400 => tf!("{} 小时前", "{} h ago", s / 3600),
        _ => tf!("{} 天前", "{} d ago", s / 86_400),
    }
}

/// Changes to one task, by whose hand.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Hands {
    pub own: u64,
    pub others: u64,
}

/// Why the connected daemon has to be restarted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Restart {
    /// It crashed repeatedly and starts no agents until then (safe mode).
    Crashed,
    /// It runs older code than the `capi` on disk (`store::start::rebuilt_since`).
    OldBuild,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Data {
    /// Depth-first, as `task.tree` returns them.
    pub nodes: Vec<Node>,
    pub deps: Vec<Dep>,
    pub ask_trees: Vec<AskTree>,
    pub loose_asks: Vec<Ask>,
    /// Evals that wait for a pick, as asks ([`super::picks`]).
    pub picks: Vec<Ask>,
    pub runs: HashMap<String, Run>,
    pub connected: bool,
    pub loaded: bool,
    pub error: Option<String>,
    /// Events seen per entity kind since the panel started: views that fetch their own data
    /// (plan docs, comments, a node's detail) refetch when the count of their kind moves.
    /// Read it through [`Data::news`], which also moves on a reconnect.
    pub bumps: HashMap<String, u64>,
    /// How often the person, and anyone else, touched each task since the app started.
    pub hands: HashMap<String, Hands>,
    /// Times captaind was connected to. Whatever was read or missed before the last one may be
    /// wrong: a read made while the daemon was down failed, and events of that time never arrive.
    pub connects: u64,
    pub captain: Option<Captain>,
    /// The connected daemon's build (`system.status`): differs from this app's after an upgrade
    /// that replaced Captain.app while it ran (see `store::notice::outdated`).
    pub daemon_build: Option<String>,
    /// Why the daemon has to be restarted, if it has to.
    pub restart: Option<Restart>,
    /// The checks going on, by task (`views::check::watch`).
    pub checking: HashMap<String, CheckNow>,
    /// Those nobody has been at for only a moment (`views::between`).
    pub between: HashSet<String>,
    /// How often each task was restored from the archive since the app started.
    pub restored: HashMap<String, u64>,
    /// The tasks the person is archiving ([`super::Store::archiving`]); what is under one goes with
    /// it, so ask [`Data::is_archiving`].
    pub archiving: HashSet<String>,
    /// Those of them whose subtasks do not go with them.
    pub archiving_alone: HashSet<String>,
}

/// How far a check is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckNow {
    /// Since its first command began.
    pub minutes: i64,
    /// What it is at when that takes long, and for how many minutes.
    pub at: Option<(String, i64)>,
}

impl Data {
    /// Moves when a page that fetches its own data about `kind` (an entity or an event type) has
    /// to read it again: something of that kind happened, or the app reconnected.
    #[must_use]
    pub fn news(&self, kind: &str) -> u64 {
        // A page that waits for a name no event has never reads again, and nothing says so.
        debug_assert!(
            kind.contains('.') || super::live::TOPICS.contains(&kind),
            "no event has the entity {kind}"
        );
        self.connects + self.bumps.get(kind).copied().unwrap_or(0)
    }

    /// [`Self::news`] of what tasks made: pull requests, files, pages. They have no topic of their
    /// own and arrive as `task` events.
    #[must_use]
    pub fn artifact_news(&self) -> u64 {
        self.news("artifact.added") + self.news("artifact.updated")
    }

    /// Keeps the ended runs of `tasks` that `before` had and this newer copy lacks: the store reads
    /// only live and the newest runs, and an opened task's older ones were fetched for it. One that
    /// was live has ended since: kept as it was, it would look at work for good.
    pub fn keep_runs(&mut self, before: &Self, tasks: &HashMap<String, u64>) {
        for (id, r) in &before.runs {
            let opened = r.task_id.as_ref().is_some_and(|t| tasks.contains_key(t));
            if opened && r.ended_at.is_some() {
                self.runs.entry(id.clone()).or_insert_with(|| r.clone());
            }
        }
    }

    /// Puts the whole texts read for opened tasks back into a newer copy of the list. After an edit
    /// elsewhere the old text stays up, still marked as cut, until the new one is read.
    pub fn fill_texts(&mut self, full: &HashMap<String, Node>) {
        for n in self.nodes.iter_mut().filter(|n| n.text_cut) {
            let Some(f) = full.get(&n.id) else { continue };
            let same = f.version == n.version;
            if same || f.brief.starts_with(&n.brief) && f.acceptance.starts_with(&n.acceptance) {
                n.brief.clone_from(&f.brief);
                n.acceptance.clone_from(&f.acceptance);
                n.text_cut = !same;
            }
        }
    }

    pub fn top_level(&self) -> impl Iterator<Item = &Node> {
        self.nodes
            .iter()
            .filter(|n| n.parent_id.is_none() && n.archived_at.is_none())
    }

    #[must_use]
    pub fn node(&self, id: &str) -> Option<&Node> {
        self.nodes.iter().find(|n| n.id == id)
    }

    /// The task that `id` was put into, which is archived since.
    #[must_use]
    pub fn merged_into(&self, id: &str) -> Option<&Node> {
        self.nodes.iter().find(|n| n.taken_over().any(|t| t == id))
    }

    pub fn children<'a>(&'a self, id: &'a str) -> impl Iterator<Item = &'a Node> {
        self.nodes
            .iter()
            .filter(move |n| n.parent_id.as_deref() == Some(id) && n.archived_at.is_none())
    }

    /// Every ask waiting on the person, tree by tree, then the ones outside any tree. Notes
    /// ([`Ask::is_note`]) are left out: nothing waits on the person there. So is a stopped worker
    /// whose task has a failed check open: that card says it too ([`Self::stopped_after`]).
    pub fn asks(&self) -> impl Iterator<Item = &Ask> {
        self.all_asks()
            .filter(|a| !a.is_note() && !self.told_by_failed_check(a) && !self.plan_not_ready(a))
            .filter(|a| !picks::is_past(self, a))
    }

    /// A review of a plan that is still being checked or changed. Home asked for an approval that
    /// the Plan page said was not needed yet (Mac mini 12/22); the card comes once it is.
    #[must_use]
    pub fn plan_not_ready(&self, a: &Ask) -> bool {
        a.kind == "plan_review"
            && a.task_id.as_deref().is_some_and(|t| {
                let root = self.root_of(t);
                self.plan_checking(root) || self.plan_in_work(root)
            })
    }

    /// A plan check still reads the tree under `root`; the daemon refuses approval until it
    /// reports (#806).
    #[must_use]
    pub fn plan_checking(&self, root: &str) -> bool {
        self.runs.values().any(|r| {
            r.purpose.as_deref() == Some("plan_check")
                && r.ended_at.is_none()
                && r.task_id
                    .as_deref()
                    .is_some_and(|t| self.root_of(t) == root)
        })
    }

    /// The leader of the draft `root` is in a turn: the plan may still change.
    #[must_use]
    pub fn plan_in_work(&self, root: &str) -> bool {
        self.node(root)
            .filter(|n| n.phase == "draft")
            .and_then(|n| self.runs.get(n.leader_run_id.as_ref()?))
            .is_some_and(|r| r.ended_at.is_none() && r.at_work())
    }

    fn told_by_failed_check(&self, a: &Ask) -> bool {
        a.worker_stopped()
            && self
                .all_asks()
                .any(|f| f.kind == "verify_fail" && f.task_id == a.task_id)
    }

    /// The ask about the worker that stopped after the failed check `a`. One failed check gave two
    /// red cards with seven buttons between them (Mac mini 12/22); its card carries both.
    #[must_use]
    pub fn stopped_after(&self, a: &Ask) -> Option<&Ask> {
        (a.kind == "verify_fail" && a.task_id.is_some())
            .then(|| {
                self.all_asks()
                    .find(|s| s.worker_stopped() && s.task_id == a.task_id)
            })
            .flatten()
    }

    /// The open asks that only tell the person something, in the same order as [`Self::asks`].
    pub fn notes(&self) -> impl Iterator<Item = &Ask> {
        self.all_asks().filter(|a| a.is_note())
    }

    /// Every open ask routed to the person, shown on a card of its own or not.
    pub fn all_asks(&self) -> impl Iterator<Item = &Ask> {
        self.ask_trees
            .iter()
            .flat_map(|t| t.asks.iter())
            .chain(self.loose_asks.iter())
            .chain(self.picks.iter())
    }

    /// The run whose terminal a node shows: the live one, else the one that did the work.
    #[must_use]
    pub fn run_of(&self, n: &Node) -> Option<&Run> {
        let id = n
            .current_run_id
            .as_ref()
            .or(n.leader_run_id.as_ref())
            .or(n.picked_run_id.as_ref())?;
        self.runs.get(id)
    }

    /// Whether the person is archiving the task itself or any task above it.
    #[must_use]
    pub fn is_archiving(&self, id: &str) -> bool {
        // Asked for every row of every redraw, and nearly always there is none.
        if self.archiving.is_empty() {
            return false;
        }
        let mut at = Some(id);
        // A loop in bad data must end.
        for _ in 0..64 {
            let Some(up) = at else { return false };
            if self.archiving.contains(up) && (up == id || !self.archiving_alone.contains(up)) {
                return true;
            }
            at = self.node(up).and_then(|n| n.parent_id.as_deref());
        }
        false
    }

    #[must_use]
    pub fn is_under(&self, id: &str, top: &str) -> bool {
        let mut cur = Some(id);
        while let Some(c) = cur {
            if c == top {
                return true;
            }
            cur = self.node(c).and_then(|n| n.parent_id.as_deref());
        }
        false
    }

    #[must_use]
    pub fn root_of<'a>(&'a self, id: &'a str) -> &'a str {
        let mut cur = id;
        while let Some(p) = self.node(cur).and_then(|n| n.parent_id.as_deref()) {
            cur = p;
        }
        cur
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_plan_review_waits_until_the_plan_stands_still() {
        let mut d = Data::default();
        d.nodes.push(Node {
            id: "t_1".into(),
            phase: "draft".into(),
            leader_run_id: Some("r_l".into()),
            ..Node::default()
        });
        d.loose_asks.push(Ask {
            task_id: Some("t_1".into()),
            kind: "plan_review".into(),
            ..Ask::default()
        });
        let run = |id: &str, role: &str, status: &str| Run {
            id: id.into(),
            task_id: Some("t_1".into()),
            role: role.into(),
            agent_status: Some(status.into()),
            ..Run::default()
        };
        d.runs.insert("r_l".into(), run("r_l", "leader", "done"));
        assert_eq!(d.asks().count(), 1);
        let mut check = run("r_c", "verifier", "working");
        check.purpose = Some("plan_check".into());
        d.runs.insert("r_c".into(), check);
        assert_eq!(d.asks().count(), 0, "a check reads it");
        d.runs.remove("r_c");
        d.runs.insert("r_l".into(), run("r_l", "leader", "working"));
        assert_eq!(d.asks().count(), 0, "its leader changes it");
        d.nodes[0].phase = "approved".into();
        assert_eq!(d.asks().count(), 1, "only a draft's plan moves");
    }

    #[test]
    fn run_reads_agent_status() {
        let r: Run = serde_json::from_value(serde_json::json!({
            "id": "r1", "agentStatus": "blocked", "agentStatusKind": "question"
        }))
        .unwrap();
        assert_eq!(r.agent_status_kind.as_deref(), Some("question"));
    }

    #[test]
    fn captain_label_has_model_context_and_checkpoint() {
        use super::{Captain, CaptainRun, unix_seconds};
        let at = "2026-12-19T06:56:23.866Z";
        assert_eq!(unix_seconds(at), Some(1_797_663_383));
        let c = Captain {
            mode: "terminal".into(),
            pending_turns: 0,
            last_checkpoint_at: Some(at.into()),
            run: Some(CaptainRun {
                state: "idle".into(),
                model: "opus".into(),
                ctx_pct: Some(41.6),
                ..CaptainRun::default()
            }),
            trial_spent_usd: None,
            spent: None,
        };
        let now = 1_797_663_383 + 190;
        assert_eq!(
            c.label(now),
            "Quoll 💤 · opus · ctx 42% · checkpoint 3 分钟前"
        );
        assert_eq!(
            c.label(now - 180),
            "Quoll 💤 · opus · ctx 42% · checkpoint 刚刚"
        );
        // Trial spend over the last 24 hours (§21.6), only once something was spent.
        let mut spent = c.clone();
        spent.trial_spent_usd = Some(4.12);
        assert!(spent.label(now - 180).ends_with(" · 评测 24h $4.12"));
        spent.trial_spent_usd = Some(0.0);
        assert!(!spent.label(now - 180).contains("实验"));
        // §8.3: Captain's cost shows in its status line, from captain.status's run.
        let status: Captain = serde_json::from_value(serde_json::json!({
            "mode": "headless",
            "pendingTurns": 1,
            "lastCheckpointAt": null,
            "run": {"state": "working", "model": "opus", "ctxPct": null,
                    "costUsd": 1.254, "costIsEstimate": false},
        }))
        .unwrap();
        assert_eq!(status.label(now), "Quoll 🔄 · opus · $1.25");
        let mut est = status.clone();
        if let Some(r) = est.run.as_mut() {
            r.cost_usd = Some(0.0421);
            r.cost_is_estimate = true;
        }
        assert_eq!(est.label(now), "Quoll 🔄 · opus · ~$0.042");
        let mut none = status;
        if let Some(r) = none.run.as_mut() {
            r.cost_usd = Some(0.0);
        }
        assert_eq!(none.label(now), "Quoll 🔄 · opus");
        let off = Captain {
            mode: "off".into(),
            ..Captain::default()
        };
        assert_eq!(off.label(now), "Quoll ⚫ 未启动");
    }

    use super::*;

    fn node(id: &str, parent: Option<&str>, state: &str) -> Node {
        Node {
            id: id.into(),
            title: id.into(),
            parent_id: parent.map(Into::into),
            display_state: state.into(),
            ..Node::default()
        }
    }

    #[test]
    fn tree_helpers_follow_parents_and_runs() {
        let mut d = Data {
            nodes: vec![
                node("t_1", None, "running"),
                node("t_2", Some("t_1"), "running"),
            ],
            ..Data::default()
        };
        d.nodes[1].current_run_id = Some("r_1".into());
        d.runs.insert(
            "r_1".into(),
            Run {
                id: "r_1".into(),
                state: "idle".into(),
                ..Run::default()
            },
        );
        assert_eq!(
            d.run_of(&d.nodes[1]).map(|r| r.state.as_str()),
            Some("idle")
        );
        d.loose_asks.push(Ask {
            task_id: Some("t_2".into()),
            ..Ask::default()
        });
        assert_eq!(d.asks().count(), 1);
        assert_eq!(d.root_of("t_2"), "t_1");
        assert_eq!(d.top_level().count(), 1);
        assert_eq!(d.children("t_1").count(), 1);
        assert_eq!(usd(0.0421, true), "~$0.042");
        assert_eq!(usd(123.4, false), "$123");
    }

    #[test]
    fn parses_task_tree_nodes_leniently() {
        let n: Node = serde_json::from_value(serde_json::json!({
            "id": "t_1", "title": "A", "parentId": null, "displayState": "todo",
            "badges": {"done": 1, "total": 3, "costUsd": 0.5}, "somethingNew": true
        }))
        .unwrap();
        assert_eq!((n.badges.done, n.badges.total), (1, 3));
    }
}
