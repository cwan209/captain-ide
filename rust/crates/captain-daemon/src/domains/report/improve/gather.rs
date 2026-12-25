//! The facts of one repository's tasks, from Quoll's own records and what is kept of each run.

// Percentages for people.
#![allow(clippy::cast_precision_loss)]

use std::collections::{BTreeMap, HashSet};
use std::fmt::Write as _;

use captain_core::{
    Ask, AskKind, AskState, Core, Run, RunPurpose, RunRole, Task, TaskPhase, Verdict,
};
use captain_protocol::CaptainError;

use super::super::build::{RunInput, build_run};
use super::super::{Report, build::DEFAULT_MAX_SEGMENTS};
use super::facts::{Cost, Fact, FactKind, Facts};
use super::families::family;
use super::pace::{Span, again, at_once};
use super::shown::{self, Shown};
use super::turns::{Turn, turns};
use crate::clock::ms_from_iso;
use crate::domains::text::clip;

/// The newest tasks say how Quoll works now; older ones were run by an older one.
pub(super) const MOST_TASKS: usize = 30;
const MOST_CALLS: usize = 60;
const MOST_CHECKS: usize = 30;
const MOST_AGAIN: usize = 10;
const MOST_FAMILIES: usize = 6;
/// In fewer runs, a repetition is chance.
const RUNS_FOR_A_FAMILY: usize = 3;
const EXAMPLE_RUNS: usize = 4;
/// Of each: a few commands before the first of the kind, which often prepare it, then those from
/// there on.
const COMMANDS_BEFORE: usize = 2;
const COMMANDS_FROM: usize = 5;
const EXAMPLE_CHARS: usize = 400;
const LONG_SLEEP_MS: u64 = 60_000;

/// One run's turns, and whose they are.
pub(super) struct RunTurns {
    role: String,
    model: String,
    turns: Vec<Turn>,
    usd: f64,
}

#[derive(Default)]
pub(super) struct Family {
    pub runs: usize,
    pub turns: usize,
    pub cost: Cost,
    /// Milliseconds of `sleep` written into its commands.
    slept: u64,
    /// One for each run.
    examples: Vec<Vec<String>>,
}

fn role_of(run: &Run) -> String {
    match run.purpose {
        Some(RunPurpose::PlanCheck) => "plan check".into(),
        _ => run.role.as_str().into(),
    }
}

pub(super) fn duration(ms: u64) -> String {
    match ms / 1000 {
        s @ 0..120 => format!("{s} s"),
        s @ 120..7200 => format!("{} min", s / 60),
        s => format!("{:.1} h", s as f64 / 3600.0),
    }
}

pub(super) fn one_line(text: &str, max: usize) -> String {
    let words: Vec<_> = text.split_whitespace().collect();
    clip(&words.join(" "), max)
}

fn closed_by_itself(a: &Ask) -> bool {
    a.state != AskState::Open && a.answer.is_none() && a.closed_by.as_deref() != Some("user")
}

fn waited(a: &Ask) -> Option<u64> {
    let (from, to) = (
        ms_from_iso(&a.created_at)?,
        ms_from_iso(a.answered_at.as_deref()?)?,
    );
    u64::try_from(to - from).ok()
}

fn called_back_shown(a: &Ask, ms: Option<u64>) -> Shown {
    let body = one_line(&a.body, 100);
    let (zh, en) = shown::long(ms.unwrap_or(0));
    if a.state == AskState::Open {
        Shown::new(
            format!("「{body}」还在等你"),
            format!("“{body}” still waits for you"),
        )
    } else if closed_by_itself(a) {
        Shown::new(
            format!("「{body}」没等你处理就自己关了"),
            format!("“{body}” closed before you did anything"),
        )
    } else if ms.is_none() {
        Shown::quoted(&body)
    } else {
        Shown::new(
            format!("「{body}」等了你 {zh}"),
            format!("“{body}” waited {en} for you"),
        )
    }
}

fn called_back(a: &Ask, task: &Task) -> Fact {
    let ms = waited(a);
    let after = ms.map_or_else(String::new, |ms| format!(" after {}", duration(ms)));
    let shown = called_back_shown(a, ms);
    let end = if a.state == AskState::Open {
        "still open".to_owned()
    } else if closed_by_itself(a) {
        let why = a.close_reason.as_deref().unwrap_or("no reason kept");
        format!("closed by itself{after} ({})", one_line(why, 80))
    } else {
        let said = one_line(a.answer.as_deref().unwrap_or("closed it"), 120);
        format!("the person said \"{said}\"{after}")
    };
    Fact {
        kind: FactKind::CalledBack,
        cost: Cost {
            calls: 1,
            ms: ms.unwrap_or(0),
            usd: 0.0,
        },
        text: format!(
            "[{}] in \"{}\": \"{}\" → {end}",
            a.kind.as_str(),
            clip(&task.title, 60),
            one_line(&a.body, 220)
        ),
        shown,
        task_id: Some(task.id.clone()),
    }
}

/// What the commands say they sleep; a loop counts once, a branch not taken counts too.
fn slept(commands: &[String]) -> u64 {
    let words = commands.iter().flat_map(|c| {
        c.split(|c: char| c.is_whitespace() || matches!(c, ';' | '&' | '|' | '(' | ')'))
            .filter(|w| !w.is_empty())
    });
    let next = words.clone().skip(1);
    words
        .zip(next)
        .filter(|(w, _)| *w == "sleep")
        .filter_map(|(_, s)| s.parse::<u64>().ok())
        .map(|s| s.saturating_mul(1000))
        .fold(0, u64::saturating_add)
}

/// What a run did around the command at `first`, the first of its kind.
fn example(commands: &[&str], first: usize) -> Vec<String> {
    let from = first.saturating_sub(COMMANDS_BEFORE);
    let shown = commands.iter().take(first + COMMANDS_FROM).skip(from);
    shown.map(|c| clip(c, EXAMPLE_CHARS)).collect()
}

/// What at least a few runs have in common, the costliest first.
pub(super) fn families(all: &[RunTurns]) -> Vec<(String, Family)> {
    let mut families: BTreeMap<String, Family> = BTreeMap::new();
    for run in all {
        let commands: Vec<&str> = run
            .turns
            .iter()
            .flat_map(|t| t.commands.iter().map(String::as_str))
            .collect();
        let mut firsts: BTreeMap<String, usize> = BTreeMap::new();
        for (i, c) in commands.iter().enumerate() {
            if let Some(k) = family(c) {
                firsts.entry(k).or_insert(i);
            }
        }
        for (k, first) in firsts {
            let f = families.entry(k).or_default();
            f.runs += 1;
            f.examples.push(example(&commands, first));
        }
        // The first turn pays for reading the whole prompt, whatever it runs. A later one that
        // runs several kinds is counted once, for the first of them.
        for t in run.turns.iter().skip(1) {
            if let Some(k) = t.commands.iter().find_map(|c| family(c)) {
                let f = families.entry(k).or_default();
                f.turns += 1;
                f.cost.add(&t.cost);
                f.slept += slept(&t.commands).min(t.cost.ms);
            }
        }
    }
    let mut families: Vec<_> = families
        .into_iter()
        .filter(|(_, f)| f.runs >= RUNS_FOR_A_FAMILY && f.turns > 0)
        .collect();
    families.sort_by(|(_, a), (_, b)| b.cost.usd.total_cmp(&a.cost.usd));
    families
}

/// A kind of command, what it cost, and how a few of its runs began it.
pub(super) fn told(name: &str, f: &Family) -> String {
    let mut text = format!(
        "`{name}` in {} runs: {} turns, {}, ${:.2}.",
        f.runs,
        f.turns,
        duration(f.cost.ms),
        f.cost.usd
    );
    if f.slept >= LONG_SLEEP_MS {
        let _ = write!(
            text,
            " Up to {} of it was `sleep` that the agents wrote.",
            duration(f.slept)
        );
    }
    text.push_str(" How some of the runs began it:");
    // Spread over all of them, so that they show what tasks far apart have in common.
    let step = f.examples.len().div_ceil(EXAMPLE_RUNS).max(1);
    for e in f.examples.iter().step_by(step) {
        text.push_str("\n   one run:");
        for c in e {
            text.push_str("\n     $ ");
            text.push_str(&c.replace('\n', "\n       "));
        }
    }
    text
}

fn repeated(all: &[RunTurns]) -> Vec<Fact> {
    families(all)
        .into_iter()
        .take(MOST_FAMILIES)
        .map(|(name, f)| Fact {
            kind: FactKind::Repeated,
            cost: f.cost,
            text: told(&name, &f),
            shown: shown::repeated(&name, f.runs, f.cost.ms),
            task_id: None,
        })
        .collect()
}

fn woken(all: &[RunTurns]) -> Option<Fact> {
    let idle: Vec<_> = all
        .iter()
        .flat_map(|r| r.turns.iter().filter(|t| t.idle).map(move |t| (&r.role, t)))
        .collect();
    let (role, example) = idle.first()?;
    let mut cost = Cost::default();
    for (_, t) in &idle {
        cost.add(&t.cost);
    }
    let text = format!(
        "{} turns, {}, ${:.2}. For example a {role}: \"{}\"",
        idle.len(),
        duration(cost.ms),
        cost.usd,
        clip(&example.label, 120)
    );
    let (zh, en) = shown::long(cost.ms);
    Some(Fact {
        kind: FactKind::Woken,
        cost,
        text,
        shown: Shown::new(
            format!("agent 被叫醒 {} 次，却没有事要做，共 {zh}", idle.len()),
            format!(
                "Agents were woken {} times with nothing to do, {en} in all",
                idle.len()
            ),
        ),
        task_id: None,
    })
}

fn spent(all: &[RunTurns], usd: f64) -> Vec<Fact> {
    let mut by: BTreeMap<(&str, &str), (usize, Cost)> = BTreeMap::new();
    for r in all {
        let (runs, cost) = by.entry((&r.role, &r.model)).or_default();
        *runs += 1;
        cost.usd += r.usd;
        cost.ms += r.turns.iter().map(|t| t.cost.ms).sum::<u64>();
    }
    let mut by: Vec<_> = by.into_iter().collect();
    by.sort_by(|(_, (_, a)), (_, (_, b))| b.usd.total_cmp(&a.usd));
    by.into_iter()
        .map(|((role, model), (runs, cost))| Fact {
            kind: FactKind::Spent,
            text: format!(
                "{role} on {model}: {runs} runs, {} at work, ${:.2}, {:.0} % of all",
                duration(cost.ms),
                cost.usd,
                100.0 * cost.usd / usd.max(f64::MIN_POSITIVE)
            ),
            shown: {
                let usd = cost.usd;
                Shown::new(
                    format!("{role}（{model}）运行 {runs} 次，${usd:.2}"),
                    format!("{role} on {model}: {runs} runs, ${usd:.2}"),
                )
            },
            cost,
            task_id: None,
        })
        .collect()
}

/// Its worker runs and its checks, on the clock. An eval runs one task several times on purpose.
fn on_the_clock(run: &Run, task: &Task, verdicts: &[Verdict], now: i64) -> Option<Span> {
    let counts = match run.role {
        RunRole::Worker | RunRole::Verifier => run.purpose.is_none() && run.trial_id.is_none(),
        _ => false,
    };
    let check = verdicts
        .iter()
        .find(|v| v.verifier_run_id.as_ref() == Some(&run.id));
    Some(Span {
        task_id: task.id.clone(),
        title: task.title.clone(),
        from: ms_from_iso(&run.created_at).filter(|_| counts)?,
        to: run.ended_at.as_deref().and_then(ms_from_iso).unwrap_or(now),
        check: check.map(|v| v.result),
    })
}

impl Report {
    /// The top-level task above `task_id`: only it knows its repository.
    pub(super) fn top_of(&self, task_id: &str) -> Result<Task, CaptainError> {
        let start = self.store.query(|c| c.task_get(task_id))?.task.task;
        let nodes = self.store.query(Core::task_nodes)?;
        let mut top = &start;
        // A parent that goes round is refused in core.
        while let Some(up) = top.parent_id.as_ref().and_then(|p| nodes.get(p)) {
            top = &up.task;
        }
        Ok(top.clone())
    }

    /// Top-level tasks in the repository of `task_id`'s, newest first.
    pub(super) fn tasks_beside(&self, task_id: &str) -> Result<Vec<Task>, CaptainError> {
        let like = self.top_of(task_id)?;
        let nodes = self.store.query(Core::task_nodes)?;
        let mut tasks: Vec<Task> = nodes
            .values()
            .map(|n| &n.task)
            .filter(|t| t.parent_id.is_none() && t.repo == like.repo && t.no_repo == like.no_repo)
            .cloned()
            .collect();
        tasks.sort_by(|a, b| b.created_at.cmp(&a.created_at).then(b.id.cmp(&a.id)));
        Ok(tasks)
    }

    pub(super) fn turns_of(&self, run: Run, now: i64) -> RunTurns {
        let (role, model, usd) = (
            role_of(&run),
            run.model.clone(),
            run.cost_usd.unwrap_or(0.0),
        );
        let commands = self.commands_of(&run).unwrap_or_default();
        let steps = self.steps_of(&run);
        let input = RunInput {
            run,
            steps,
            asks: Vec::new(),
        };
        let (_, segs) = build_run(&input, now, DEFAULT_MAX_SEGMENTS);
        RunTurns {
            role,
            model,
            usd,
            turns: turns(&input.run, &segs, &commands),
        }
    }

    /// What the tasks of one repository have in common; `task_id` is any task of it.
    pub fn facts(&self, task_id: &str) -> Result<Facts, CaptainError> {
        let now = self.rt.clock.now_ms();
        let mut out = Facts::default();
        let mut all = Vec::new();
        let mut checks = Vec::new();
        let mut pace = Vec::new();
        let mut redone = Vec::new();
        for root in self.tasks_beside(task_id)? {
            if out.tasks.len() == MOST_TASKS {
                break;
            }
            let approved = self.store.query(|c| c.tree_approved_at(&root.id))?;
            let approved = match (approved, root.phase) {
                // While the plan is made, a question is what the person is there for.
                (_, TaskPhase::Draft) => None,
                (at, TaskPhase::Approved) => at.or_else(|| Some(root.created_at.clone())),
            };
            let after = |a: &Ask| approved.as_ref().is_some_and(|at| a.created_at > *at);
            let mut started = false;
            let (mut workers, mut verifiers) = (Vec::new(), Vec::new());
            let mut seen = HashSet::new();
            for t in self.subtree(&root.id)? {
                let verdicts = self.store.query(|c| c.verdict_list(&t.task.id))?;
                for run in self.runs_of(&t.task.id)? {
                    started = true;
                    if let Some(span) = on_the_clock(&run, &t.task, &verdicts, now) {
                        if run.role == RunRole::Worker {
                            workers.push(span);
                        } else {
                            verifiers.push(span);
                        }
                    }
                    out.usd += run.cost_usd.unwrap_or(0.0);
                    all.push(self.turns_of(run, now));
                }
                for a in self.asks_of(&t.task.id)? {
                    if !seen.insert(a.id.clone()) {
                        continue;
                    }
                    if a.route_to == "user" && a.author != "user" && after(&a) {
                        out.called_back += 1;
                        out.closed_by_themselves += u64::from(closed_by_itself(&a));
                        out.facts.push(called_back(&a, &t.task));
                    } else if a.kind == AskKind::VerifyFail && a.route_to != "user" {
                        checks.push(Fact {
                            kind: FactKind::CheckFailed,
                            cost: Cost::default(),
                            text: one_line(&a.body, 260),
                            shown: shown::check_failed(&t.task.title, &a.body),
                            task_id: Some(t.task.id.clone()),
                        });
                    }
                }
            }
            if let Some(at) = approved.as_deref().and_then(ms_from_iso) {
                pace.extend(at_once(&root.id, &root.title, at, &workers));
            }
            redone.extend(again(&workers, &verifiers));
            if started {
                out.tasks.push((root.id, root.title));
            }
        }
        out.facts.truncate(MOST_CALLS);
        out.facts.extend(pace);
        redone.sort_by_key(|f| std::cmp::Reverse(f.cost.ms));
        redone.truncate(MOST_AGAIN);
        out.facts.extend(redone);
        out.facts.extend(repeated(&all));
        out.facts.extend(woken(&all));
        checks.truncate(MOST_CHECKS);
        out.facts.extend(checks);
        let usd = out.usd;
        out.facts.extend(spent(&all, usd));
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::slept;

    #[test]
    fn it_adds_up_what_commands_sleep() {
        let commands = ["sleep 75; open x && (sleep 5)", "echo sleepy sleep $N"];
        assert_eq!(slept(&commands.map(str::to_owned)), 80_000);
    }
}
