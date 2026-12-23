//! What the PR strip on the task page says (Luke 12/22: "pr 很重要，应该一眼就能看到"): `task.prs`
//! read leniently, put in order, in words. The strip itself is [`super::prs_view`].
//!
//! Red only where the person is needed: a failing check an agent is on is amber.

use serde::Deserialize;
use serde_json::{Value, json};

use super::links::PrStatus;
use super::menu::calls::Call;
use crate::store::model::{ago, unix_seconds};
use crate::ui::tone::Tone;
use crate::{t, tf};

mod unread;

/// More open PRs than this fold away, so the strip leaves the page its room.
const AT_ONCE: usize = 3;

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Doing {
    pub state: String,
    pub about: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Pr {
    pub task_id: String,
    pub url: String,
    pub key: Option<String>,
    pub title: Option<String>,
    pub status: Option<PrStatus>,
    pub polled_at: Option<String>,
    pub source_state: Option<String>,
    pub source_error: Option<String>,
    pub doing: Doing,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Failed {
    pub task_id: String,
    pub step: String,
    pub reason: String,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Prs {
    pub items: Vec<Pr>,
    pub failed: Vec<Failed>,
}

#[must_use]
pub fn fetch(task: &str) -> Call {
    Call::new("task.prs", json!({"id": task}), "")
}

/// The task whose PRs nobody looks after once `call` went through: it is archived, deleted or
/// cancelled, and Captain closes no PR on GitHub.
#[must_use]
pub fn left_open_by(call: &Call) -> Option<String> {
    let gone = match call.method {
        "task.archive" | "task.delete" => true,
        "task.update" => {
            call.params.pointer("/patch/intent").and_then(Value::as_str) == Some("cancelled")
        }
        _ => false,
    };
    let id = call.params.get("id").and_then(Value::as_str)?;
    gone.then(|| id.to_owned())
}

/// What to add to the notice about the open ones among `task.prs`; empty without any.
#[must_use]
pub fn still_open(result: &Value) -> String {
    let open: Vec<String> = read(result)
        .items
        .into_iter()
        .filter(|p| p.status.as_ref().is_some_and(|s| s.state == "OPEN"))
        .map(|p| p.key.unwrap_or(p.url))
        .collect();
    match open.as_slice() {
        [] => String::new(),
        [one] => tf!(
            "。它的 PR {one} 在 GitHub 上还开着",
            ". Its PR {one} is still open on GitHub"
        ),
        [first, ..] => tf!(
            "。它有 {} 个 PR 在 GitHub 上还开着（{first} 等）",
            ". {} of its PRs are still open on GitHub ({first} and others)",
            open.len()
        ),
    }
}

/// An unreadable answer is no PRs.
#[must_use]
pub fn read(result: &Value) -> Prs {
    let mut prs: Prs = serde_json::from_value(result.clone()).unwrap_or_default();
    // The daemon says "you" while a card is open. Only the merge being left stays the person's
    // after the card was answered, and also when no rule makes one.
    for p in &mut prs.items {
        if p.doing.state == "watching" && p.status.as_ref().is_some_and(only_merge_left) {
            p.doing = Doing {
                state: "you".into(),
                about: Some("approved".into()),
            };
        }
    }
    prs
}

fn only_merge_left(s: &PrStatus) -> bool {
    s.state == "OPEN"
        && !s.draft
        && s.review.as_deref() == Some("APPROVED")
        && matches!(s.checks.as_deref(), None | Some("SUCCESS"))
        && s.mergeable == "MERGEABLE"
}

/// How the strip's own look at GitHub goes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Look {
    pub busy: bool,
    /// Why it brought nothing, for a PR `task.prs` has no reason about.
    pub failed: Option<String>,
}

/// What a row's button does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Act {
    /// Opens the PR in the browser.
    Open(String),
    /// The task page with the card about it.
    Handle(String),
}

pub type Words = (String, Tone);

/// One line of the strip.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    /// Its place in the order, the most urgent first.
    rank: u8,
    pub state: Words,
    pub title: String,
    /// The repository, and the subtask it belongs to.
    pub place: String,
    pub facts: Vec<Words>,
    pub doing: Option<Words>,
    /// Why GitHub could not be read and what to do; as long as it needs to be.
    pub note: Option<Words>,
    /// An agent is at it, or it is being read, right now.
    pub busy: bool,
    pub act: Act,
    /// It has no state, or an old one, and 刷新状态 could read it.
    pub refresh: bool,
}

impl Row {
    /// Merged or closed.
    #[must_use]
    pub const fn ended(&self) -> bool {
        self.rank >= ENDED
    }

    /// All of it in one line, for screen readers and tests.
    #[must_use]
    pub fn label(&self) -> String {
        let facts = self.facts.iter().map(|(t, _)| t.as_str());
        [self.state.0.as_str(), &self.title, &self.place]
            .into_iter()
            .chain(facts)
            .chain(self.doing.iter().chain(&self.note).map(|(t, _)| t.as_str()))
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" · ")
    }
}

const YOURS: u8 = 0;
const AGENTS: u8 = 1;
const QUIET: u8 = 2;
const ENDED: u8 = 3;

fn place(repo: &str, task: &str, page: &str, title: &dyn Fn(&str) -> Option<String>) -> String {
    let from = (task != page)
        .then(|| title(task))
        .flatten()
        .map(|t| tf!("子任务「{t}」", "subtask “{t}”"));
    match (repo.is_empty(), from) {
        (false, Some(f)) => format!("{repo} · {f}"),
        (true, Some(f)) => f,
        (_, None) => repo.to_owned(),
    }
}

/// Checks, review and conflicts of an open PR. `yours`: nobody but the person is on what is wrong.
fn facts(s: &PrStatus, yours: bool) -> Vec<Words> {
    let bad = if yours { Tone::NeedsYou } else { Tone::Caution };
    let checks = match s.checks.as_deref() {
        Some("SUCCESS") => Some((t!("CI 过了", "CI passed").into(), Tone::Success)),
        Some("FAILURE" | "ERROR") => Some((t!("CI 没过", "CI failed").into(), bad)),
        Some("PENDING" | "EXPECTED") => Some((t!("CI 在跑", "CI running").into(), Tone::Muted)),
        Some(other) => Some((format!("CI {other}"), Tone::Muted)),
        None => None,
    };
    let review = match s.review.as_deref() {
        Some("APPROVED") => Some((t!("已批准", "approved"), Tone::Success)),
        Some("CHANGES_REQUESTED") => Some((t!("要求修改", "changes requested"), bad)),
        Some("REVIEW_REQUIRED") => Some((t!("等 review", "awaiting review"), Tone::Muted)),
        _ => None,
    };
    let merge = match s.mergeable.as_str() {
        "CONFLICTING" => Some((t!("有冲突", "conflicts"), bad)),
        "MERGEABLE" => Some((t!("没有冲突", "no conflicts"), Tone::Muted)),
        _ => None,
    };
    let owned = |(text, tone): (&str, Tone)| (text.to_owned(), tone);
    checks
        .into_iter()
        .chain(review.map(owned))
        .chain(merge.map(owned))
        .collect()
}

/// What Captain is doing about an open PR.
fn doing(p: &Pr, now_s: i64) -> Option<Words> {
    let about = p.doing.about.as_deref();
    let (text, tone) = match p.doing.state.as_str() {
        "working" => (
            match about {
                Some("ci") => t!("agent 正在修 CI", "an agent is fixing CI"),
                Some("conflict") => t!("agent 正在解决冲突", "an agent is resolving conflicts"),
                Some("review") => t!(
                    "agent 正在按 review 修改",
                    "an agent is addressing the review"
                ),
                _ => t!("agent 正在看评论", "an agent is reading the comments"),
            },
            Tone::Running,
        ),
        "told" => (
            t!(
                "已告诉 agent，它现在没在动",
                "an agent was told, but is idle"
            ),
            Tone::Caution,
        ),
        "you" if about == Some("approved") => {
            (t!("等你合并", "waiting for you to merge"), Tone::NeedsYou)
        }
        "you" => (t!("等你处理", "waiting for you"), Tone::NeedsYou),
        "nobody" => (t!("没有 agent 在处理", "no agent is on it"), Tone::NeedsYou),
        // Its agent's changes are on the PR: the next look is the reviewer's.
        "watching" if about == Some("review") => (
            t!("改好了，等审阅者再看", "changed, waiting for the reviewer"),
            Tone::Muted,
        ),
        "watching" => {
            let seen = p.polled_at.as_deref().and_then(unix_seconds);
            let ago = seen.map(|at| ago(now_s - at)).unwrap_or_default();
            let failing = p.source_state.as_deref().is_some_and(|s| s != "ok");
            return Some(if failing {
                (
                    tf!(
                        "没读到最新的，这是 {ago}的状态",
                        "not up to date, as of {ago}"
                    ),
                    Tone::Caution,
                )
            } else {
                (
                    tf!("在盯着，{ago}看过", "watching, checked {ago}"),
                    Tone::Muted,
                )
            });
        }
        _ => return None,
    };
    Some((text.to_owned(), tone))
}

/// The state and the note of a PR nobody has read yet.
fn unread_words(p: &Pr, look: &Look) -> (Words, Option<Words>) {
    let why = if p.key.is_none() {
        Some(
            t!(
                "Captain 只能读 github.com 上的 PR。",
                "Captain only reads PRs on github.com."
            )
            .to_owned(),
        )
    } else if look.busy {
        None
    } else {
        p.source_error
            .as_ref()
            .or(look.failed.as_ref())
            .map(|e| unread::explain(e))
    };
    match why {
        Some(why) => (
            (t!("读不到", "Can't read").to_owned(), Tone::Caution),
            Some((why, Tone::Caution)),
        ),
        None if look.busy => ((t!("读取中", "Reading").to_owned(), Tone::Muted), None),
        None => (
            (t!("没读到", "Not read").to_owned(), Tone::Muted),
            Some((
                t!(
                    "还没从 GitHub 读到状态，点「刷新状态」再读一次。",
                    "GitHub has not answered about it yet. Refresh to try again."
                )
                .to_owned(),
                Tone::Muted,
            )),
        ),
    }
}

fn row(p: &Pr, page: &str, title: &dyn Fn(&str) -> Option<String>, look: &Look, now_s: i64) -> Row {
    let (repo, number) = p
        .key
        .as_deref()
        .and_then(|k| k.rsplit_once('#'))
        .unwrap_or_default();
    // Until GitHub gives its title, its task's says more than a bare number.
    let own = p.title.clone().filter(|t| !t.is_empty());
    let borrowed = own.is_none().then(|| title(&p.task_id)).flatten();
    let page = if borrowed.is_some() { &p.task_id } else { page };
    let name = own.or(borrowed).unwrap_or_default();
    let name = match (number.is_empty(), name.is_empty()) {
        (false, _) => format!("#{number} {name}").trim_end().to_owned(),
        (true, false) => name,
        (true, true) => p.url.clone(),
    };
    let yours = matches!(p.doing.state.as_str(), "you" | "nobody");
    let (state, rank) = match p.status.as_ref().map(|s| (s.state.as_str(), s.draft)) {
        Some(("MERGED", _)) => ((t!("已合并", "Merged"), Tone::Success), ENDED),
        Some(("CLOSED", _)) => ((t!("已关闭", "Closed"), Tone::Muted), ENDED),
        Some((_, draft)) => {
            let word = if draft {
                t!("草稿", "Draft")
            } else {
                t!("开着", "Open")
            };
            let rank = match p.doing.state.as_str() {
                "you" | "nobody" => YOURS,
                "working" | "told" => AGENTS,
                _ => QUIET,
            };
            ((word, Tone::Text), rank)
        }
        None => (("", Tone::Muted), QUIET),
    };
    let open = p.status.as_ref().filter(|_| rank < ENDED);
    let unread = p.status.is_none();
    let (state, note) = if unread {
        unread_words(p, look)
    } else {
        let failing = p.source_state.as_deref().is_some_and(|s| s != "ok");
        // Refreshing by hand does not change what the daemon says of its source: without this its
        // old reason stayed ("no network" after the login expired) and the button seemed dead.
        let why = look.failed.as_ref().or(p.source_error.as_ref());
        let why = why.filter(|_| failing && rank < ENDED);
        let note = why.map(|e| (unread::explain(e), Tone::Caution));
        ((state.0.to_owned(), state.1), note)
    };
    Row {
        rank,
        state,
        title: name,
        place: place(repo, &p.task_id, page, title),
        facts: open.map_or_else(Vec::new, |s| facts(s, yours)),
        doing: open.and_then(|_| doing(p, now_s)),
        busy: (open.is_some() && p.doing.state == "working")
            || ((unread || note.is_some()) && look.busy),
        act: Act::Open(p.url.clone()),
        refresh: p.key.is_some() && (unread || note.is_some()),
        note,
    }
}

fn failed_row(f: &Failed, page: &str, title: &dyn Fn(&str) -> Option<String>) -> Row {
    let (state, what) = if f.step == "push" {
        (t!("没推上去", "Not pushed"), t!("推送失败", "Push failed"))
    } else {
        (
            t!("没开成", "Not opened"),
            t!("推上去了，但 PR 没开成", "Pushed, but no PR was opened"),
        )
    };
    let why = f.reason.lines().next().unwrap_or_default();
    Row {
        rank: YOURS,
        state: (state.to_owned(), Tone::NeedsYou),
        title: title(&f.task_id).unwrap_or_default(),
        place: String::new(),
        facts: vec![(tf!("{what}：{why}", "{what}: {why}"), Tone::NeedsYou)],
        doing: Some((t!("等你处理", "waiting for you").to_owned(), Tone::NeedsYou)),
        note: None,
        busy: false,
        act: Act::Handle(if f.task_id.is_empty() {
            page.to_owned()
        } else {
            f.task_id.clone()
        }),
        refresh: false,
    }
}

/// The rows for the page of `page`: what waits on the person, then what an agent is on, then the
/// rest; those that ended last. `title` names a task.
#[must_use]
pub fn rows(
    prs: &Prs,
    page: &str,
    title: &dyn Fn(&str) -> Option<String>,
    look: &Look,
    now_s: i64,
) -> Vec<Row> {
    let mut rows: Vec<Row> = prs
        .failed
        .iter()
        .map(|f| failed_row(f, page, title))
        .chain(prs.items.iter().map(|p| row(p, page, title, look, now_s)))
        .collect();
    rows.sort_by_key(|r| r.rank);
    rows
}

/// How many of `rows` show without unfolding: the open ones, up to three, or the last that ended.
#[must_use]
pub fn shown(rows: &[Row]) -> usize {
    let open = rows.iter().filter(|r| !r.ended()).count();
    open.clamp(1, AT_ONCE).min(rows.len())
}

/// `还有 3 个（2 个已结束）`, for the fold.
#[must_use]
pub fn more(hidden: &[Row]) -> String {
    let (n, ended) = (hidden.len(), hidden.iter().filter(|r| r.ended()).count());
    match ended {
        0 => tf!("还有 {n} 个", "{n} more"),
        _ if ended == n => tf!("还有 {n} 个已合并或关闭", "{n} more, merged or closed"),
        _ => tf!(
            "还有 {n} 个，其中 {ended} 个已合并或关闭",
            "{n} more, {ended} of them merged or closed"
        ),
    }
}

/// `5 个 PR · 1 个等你 · 1 个 agent 在处理`; a single one speaks for itself.
#[must_use]
pub fn summary(rows: &[Row]) -> Vec<Words> {
    if rows.len() < 2 {
        return Vec::new();
    }
    let count = |rank| rows.iter().filter(|r| r.rank == rank).count();
    // A push that failed has a row but no PR yet.
    let n = rows
        .iter()
        .filter(|r| matches!(r.act, Act::Open(_)))
        .count();
    let (yours, agents) = (count(YOURS), count(AGENTS));
    let mut out = Vec::new();
    if n > 0 {
        out.push((tf!("{n} 个 PR", "{n} PRs"), Tone::Muted));
    }
    if yours > 0 {
        out.push((
            tf!("{yours} 个等你", "{yours} waiting for you"),
            Tone::NeedsYou,
        ));
    }
    if agents > 0 {
        out.push((
            tf!("{agents} 个交给了 agent", "{agents} with an agent"),
            Tone::Running,
        ));
    }
    out
}

#[cfg(test)]
mod tests;
