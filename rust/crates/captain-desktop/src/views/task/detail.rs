//! The task's detail beside its terminal: what the TUI's `detail_lines` says, as data the
//! GPUI view lays out (title, meta, schedule, dependencies, evidence, run, cost, brief, acceptance).

use super::menu::is_live;
use super::repo::Place;
use super::rows::still_waits;
use crate::store::model::{Ask, Data, Node, Reshaped, Run, usd};
use crate::views::score;
use crate::views::sidebar::rollup::Rollup;
use crate::views::standing::standing;
use crate::views::status::{Status, done_of};
use crate::{t, tf};

/// The void ask's marker (verify/service.rs; both wordings end like this).
const VOID: &str = "verdict is void.";

/// How the evidence line reads. A failed check is shown, not asked: its Needs-you card is the red
/// one, so `Bad` is a neutral warning, never red.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Evidence {
    Checking,
    Pass,
    Bad,
    /// An earlier round's verdict: the task was reopened since (Y25).
    Old,
}

/// `evidence` as an earlier round's once the task was reopened after its verdict (Y25): a green
/// 通过 must not read as this round's. A check running now keeps its own line.
#[must_use]
pub fn from_last_round(evidence: Option<(Evidence, String)>) -> Option<(Evidence, String)> {
    evidence.map(|(kind, text)| match kind {
        Evidence::Checking | Evidence::Old => (kind, text),
        Evidence::Pass | Evidence::Bad => (
            Evidence::Old,
            tf!(
                "上一轮：{text}（之后重新打开了）",
                "Last round: {text} (reopened since)"
            ),
        ),
    })
}

/// Another task named on the panel; a click opens its page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskRef {
    pub id: String,
    pub title: String,
}

/// One of the key-figure tiles under the verdict badge (Luke 12/21, design A): a big value, a
/// small grey label.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tile {
    pub id: &'static str,
    pub value: String,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Detail {
    pub id: String,
    pub title: String,
    pub status: Status,
    /// `等你处理 · 看计划`, the words under its title in the sidebar, less the count, which has a
    /// tile here; None when another line says it.
    pub standing: Option<String>,
    /// `草稿 · sonnet · high · 大小 M · 批次 2 · 关键`: the grey line of what matters
    /// less; the verdict, progress, cost and run are the badge and tiles above it (Luke 12/21).
    pub meta: String,
    /// `仓库 x`, on a top-level task: a click changes it.
    pub repo: Option<String>,
    /// The tasks it waits on, and those waiting on it.
    pub waits: Vec<TaskRef>,
    pub holds: Vec<TaskRef>,
    /// The same once nobody waits any more: what came before it, and what comes after.
    pub before: Vec<TaskRef>,
    pub after: Vec<TaskRef>,
    /// `拆自「清单」：能同时做`: changes of its size after the plan was approved.
    pub reshaped: Vec<String>,
    pub evidence: Option<(Evidence, String)>,
    /// Who gave the verdict: `验收者 opus` or `检查命令`. Clicking the line lists the verdicts.
    pub judged_by: Option<String>,
    /// Progress, cost and the run, each when there is one.
    pub tiles: Vec<Tile>,
    /// A draft's alternative splits waiting for a pick.
    pub options: usize,
    pub brief: String,
    pub acceptance: String,
}

fn is_void(a: &Ask) -> bool {
    a.state == "open" && a.body.contains(VOID)
}

/// A verdict whose worktree changed under the check reads void, not PASS (#304).
fn voided(d: &Data, id: &str) -> bool {
    d.asks()
        .any(|a| a.task_id.as_deref() == Some(id) && is_void(a))
}

fn is_plan_check(r: &Run) -> bool {
    r.purpose.as_deref() == Some("plan_check")
}

fn checking(d: &Data, n: &Node, plan: bool) -> bool {
    d.runs.values().any(|r| {
        r.task_id.as_deref() == Some(&n.id)
            && is_live(r)
            && if plan {
                is_plan_check(r)
            } else {
                r.role == "verifier" && !is_plan_check(r)
            }
    })
}

/// `PASS 2/2`, `FAIL 1/3 检查`, or the void wording.
fn verdict(d: &Data, n: &Node) -> Option<String> {
    if voided(d, &n.id) {
        return Some(
            t!(
                "验收作废（验收时工作区变了）",
                "Verification void (the worktree changed during the check)"
            )
            .into(),
        );
    }
    let got = n.verdict.as_ref()?;
    Some(score::words(&got.result, got.passed, got.total))
}

/// `批次 2 · 关键`, for a subtask the scheduler placed.
fn wave(n: &Node) -> Option<String> {
    n.wave.filter(|_| n.parent_id.is_some()).map(|w| {
        let crit = if n.on_critical_path {
            t!(" · 关键路径", " · critical path")
        } else {
            ""
        };
        tf!("批次 {}{crit}", "batch {}{crit}", w + 1)
    })
}

/// Who gave the newest verdict: the check commands, or the verifier agent (its model from its
/// newest run on this task).
fn judged_by(d: &Data, n: &Node) -> Option<String> {
    let v = n.verdict.as_ref()?;
    if score::accepted(&v.result, v.passed, v.total) {
        return Some(t!("你", "you").into());
    }
    if v.stage == "commands" {
        return Some(t!("检查命令", "check commands").into());
    }
    let model = d
        .runs
        .values()
        .filter(|r| {
            r.task_id.as_deref() == Some(&n.id) && r.role == "verifier" && !is_plan_check(r)
        })
        .max_by(|a, b| a.ended_at.cmp(&b.ended_at))
        .map(|r| r.model.clone());
    Some(match model {
        Some(m) => tf!("验收者 {m}", "verifier {m}"),
        None => t!("验收者", "verifier").into(),
    })
}

/// The meta line, as the TUI's `meta_of`, less what other lines say.
#[must_use]
pub fn meta(d: &Data, n: &Node) -> String {
    if n.is_option {
        return tf!(
            "方案 · {}",
            "Option · {}",
            n.brief.lines().next().unwrap_or("")
        );
    }
    let mut parts: Vec<String> = Vec::new();
    if n.phase == "draft" {
        parts.push(t!("草稿", "draft").into());
    }
    // With a run, the run line names its agent and model; without, the planned model.
    if d.run_of(n).is_none() {
        parts.extend(n.model.clone());
    }
    parts.extend(n.effort.clone());
    if let Some(s) = &n.size {
        parts.push(tf!("大小 {s}", "size {s}"));
    }
    parts.extend(wave(n));
    parts.join(" · ")
}

/// Where a tree works, on its top-level task only: subtasks share it.
fn repo_line(n: &Node) -> Option<String> {
    if n.parent_id.is_some() || n.is_option {
        return None;
    }
    match Place::of(n) {
        Place::Workspace => None,
        p @ Place::None => Some(p.label()),
        p @ Place::Repo(_) => Some(tf!("仓库 {}", "Repo {}", p.label())),
    }
}

/// `$0.25` over `本节点 $0.050` (the total is the big figure), or None when nothing was spent.
/// Labels stay a few words: a tile is a third of a 280px column.
fn cost_tile(n: &Node) -> Option<Tile> {
    let b = &n.badges;
    if b.cost_usd <= 0.0 {
        return None;
    }
    let label = if (b.own_cost_usd - b.cost_usd).abs() < 1e-9 {
        t!("花费", "cost").to_owned()
    } else if b.own_cost_usd <= 0.0 {
        t!("全在子任务", "all in subtasks").to_owned()
    } else {
        let own = usd(b.own_cost_usd, b.cost_is_estimate);
        tf!("本节点 {own}", "{own} here")
    };
    Some(Tile {
        id: "detail-tile-cost",
        value: usd(b.cost_usd, b.cost_is_estimate),
        label,
    })
}

/// A brief down to the part that only agents read, which the Plan page leaves out too.
fn for_the_person(brief: &str) -> &str {
    let agents = brief
        .match_indices("## For the agent")
        .map(|(at, _)| at)
        .find(|at| *at == 0 || brief[..*at].ends_with('\n'));
    agents.map_or(brief, |at| &brief[..at]).trim()
}

fn reshaped(d: &Data, r: &Reshaped) -> Option<String> {
    // By its name now; one put into another is archived and keeps the old one.
    let title = d.node(&r.task_id).map_or(&r.title, |n| &n.title);
    let why = &r.why;
    Some(match r.how.as_str() {
        "split_from" => tf!("拆自「{title}」：{why}", "Split from \"{title}\": {why}"),
        "split_into" => tf!("拆出「{title}」：{why}", "Split off \"{title}\": {why}"),
        "merged" => tf!("并入了「{title}」：{why}", "Took over \"{title}\": {why}"),
        // A newer daemon's word.
        _ => return None,
    })
}

fn tiles(d: &Data, n: &Node) -> Vec<Tile> {
    let progress = done_of(d, n).map(|(done, total)| Tile {
        id: "detail-tile-progress",
        value: format!("{done}/{total}"),
        label: t!("子任务完成", "subtasks done").to_owned(),
    });
    // No run tile: the terminal's head already says `opus · 已结束` (Mac check 12/21).
    [progress, cost_tile(n)].into_iter().flatten().collect()
}

#[must_use]
pub fn detail(d: &Data, n: &Node) -> Detail {
    let refer = |id: &str| TaskRef {
        id: id.to_owned(),
        title: d.node(id).map_or("?".to_owned(), |x| x.title.clone()),
    };
    let blockers = |waiting: bool| {
        d.deps
            .iter()
            .filter(|x| x.blocked_id == n.id && still_waits(d, x) == waiting)
            .map(|x| {
                let mut first = refer(&x.blocker_id);
                if waiting && x.until_merged == Some(true) {
                    first.title += t!("（合并后开始）", " (starts once merged)");
                }
                first
            })
            .collect()
    };
    let blocked = |waiting: bool| {
        d.deps
            .iter()
            .filter(|x| x.blocker_id == n.id && still_waits(d, x) == waiting)
            .map(|x| refer(&x.blocked_id))
            .collect()
    };
    // While a check runs the old verdict is hidden, so it is never read as the new one. An archive
    // stops the check, which is no news about the task.
    let archiving = d.is_archiving(&n.id);
    let evidence = if !archiving && checking(d, n, false) {
        Some((Evidence::Checking, t!("验收中…", "Verifying…").to_owned()))
    } else if !archiving && checking(d, n, true) {
        Some((
            Evidence::Checking,
            t!(
                "计划检查中：查出的问题由负责人处理",
                "Checking the plan: the leader deals with what it finds"
            )
            .to_owned(),
        ))
    } else {
        verdict(d, n).map(|v| {
            let bad = n.verdict.as_ref().is_some_and(|x| x.result != "pass") || voided(d, &n.id);
            (if bad { Evidence::Bad } else { Evidence::Pass }, v)
        })
    };
    let judged = evidence
        .as_ref()
        .filter(|e| e.0 != Evidence::Checking)
        .and_then(|_| judged_by(d, n));
    let below = Rollup::new(d);
    let status = below.status(d, n);
    // The line about a check says so itself, and the grey line says 草稿.
    let said = status == Status::Draft
        || (evidence.as_ref()).is_some_and(|e| e.0 == Evidence::Checking)
            && status != Status::NeedsYou;
    Detail {
        id: n.id.clone(),
        title: n.title.clone(),
        status,
        standing: standing(d, n, status, below.doing(n, status), None).filter(|_| !said),
        meta: meta(d, n),
        repo: repo_line(n),
        waits: blockers(true),
        holds: blocked(true),
        before: blockers(false),
        after: blocked(false),
        reshaped: n.reshaped.iter().filter_map(|r| reshaped(d, r)).collect(),
        evidence,
        judged_by: judged,
        tiles: tiles(d, n),
        options: if n.phase == "draft" {
            d.children(&n.id).filter(|x| x.is_option).count()
        } else {
            0
        },
        brief: for_the_person(&n.brief).to_owned(),
        acceptance: n.acceptance.trim().to_owned(),
    }
}

/// Characters a line of a `width` px column holds, roughly (14 px CJK, 24 px padding; Latin fits
/// more): 18 at the default 280, 44 at 640, so a wide column folds later (Mac check 12/21).
#[must_use]
#[allow(clippy::cast_precision_loss)] // n stays under 200.
pub fn line_chars(width: f32) -> usize {
    let mut n = 12;
    while (n + 1) as f32 * 14.0 + 24.0 <= width && n < 200 {
        n += 1;
    }
    n
}

/// A brief or done-when that is worth folding: at least two lines past `lines` (by hard lines,
/// or by wrapping at `chars` a line); folding away one line only adds a click (Mac check 12/21).
#[must_use]
pub fn is_long(text: &str, lines: usize, chars: usize) -> bool {
    text.lines().count() > lines + 1 || text.chars().count() > (lines + 1) * chars
}

/// The first `lines` lines of `text`, cut to what fits in them, ending in `…`.
#[must_use]
pub fn folded(text: &str, lines: usize, chars: usize) -> String {
    let head = text.lines().take(lines).collect::<Vec<_>>().join("\n");
    let mut out: String = head.chars().take(lines * chars).collect();
    // Not inside a word: "saves both ta…" (Mac mini 12/22). Chinese has no spaces to go back to.
    let mid_word = |c: Option<char>| c.is_some_and(|c| c.is_ascii_alphanumeric());
    if mid_word(out.chars().last())
        && mid_word(head[out.len()..].chars().next())
        && let Some(at) = out
            .rfind(char::is_whitespace)
            .filter(|at| out.len() - at < 24)
    {
        out.truncate(at);
    }
    // Nor inside code: a lone tick stayed on the page ("2. 可以按 `…").
    let last = out.lines().next_back().unwrap_or_default();
    if last.matches('`').count() % 2 == 1
        && let Some(at) = out.rfind('`')
    {
        out.truncate(at);
        out.truncate(out.trim_end().len());
    }
    out.push('…');
    out
}

#[cfg(test)]
mod tests;
