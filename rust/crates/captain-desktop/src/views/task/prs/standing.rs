//! Where an open PR stands: the one word its line leads with (Luke 12/24: a conflict is a status of
//! its own), and what else is worth saying beside it.

use super::{Pr, PrStatus, Words};
use crate::store::model::{ago, unix_seconds};
use crate::ui::tone::Tone;
use crate::{t, tf};

/// Something about a PR that somebody has to fix.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Problem {
    Conflict,
    Ci,
    Review,
}

impl Problem {
    /// All of a PR's, the most pressing first.
    fn all(s: &PrStatus) -> Vec<Self> {
        [
            (s.mergeable == "CONFLICTING", Self::Conflict),
            (
                matches!(s.checks.as_deref(), Some("FAILURE" | "ERROR")),
                Self::Ci,
            ),
            (
                s.review.as_deref() == Some("CHANGES_REQUESTED"),
                Self::Review,
            ),
        ]
        .into_iter()
        .filter_map(|(is, problem)| is.then_some(problem))
        .collect()
    }

    /// As `task.prs` names it.
    fn named(about: &str) -> Option<Self> {
        match about {
            "conflict" => Some(Self::Conflict),
            "ci" => Some(Self::Ci),
            "review" => Some(Self::Review),
            _ => None,
        }
    }

    fn word(self) -> &'static str {
        match self {
            Self::Conflict => t!("有冲突", "Conflicts"),
            Self::Ci => t!("CI 没过", "CI failed"),
            Self::Review => t!("要求修改", "Changes requested"),
        }
    }

    /// Red only while nobody but the person can fix it; a review is an answer, not a failure.
    fn tone(self, doing: &str, answered: bool) -> Tone {
        match (doing, self) {
            ("watching", Self::Review) if answered => Tone::Muted,
            ("told" | "watching", _) => Tone::Caution,
            (_, Self::Review) => Tone::Waiting,
            _ => Tone::NeedsYou,
        }
    }
}

pub(super) struct Standing {
    pub state: Words,
    pub facts: Vec<Words>,
    /// Who is on it, where the state does not say so.
    pub doing: Option<Words>,
}

pub(super) fn standing(p: &Pr, s: &PrStatus, now_s: i64) -> Standing {
    let (doing, about) = (p.doing.state.as_str(), p.doing.about.as_deref());
    let problems = Problem::all(s);
    let named = about.and_then(Problem::named);
    let lead = named
        .filter(|n| doing == "working" || problems.contains(n))
        .or_else(|| problems.first().copied().filter(|_| doing != "working"));
    let running = matches!(s.checks.as_deref(), Some("PENDING" | "EXPECTED"));
    let (word, tone) = match lead {
        _ if doing == "working" => (at_work(lead), Tone::Running),
        Some(problem) => {
            let answered = about == Some("review");
            (problem.word(), problem.tone(doing, answered))
        }
        None if doing == "you" && about == Some("approved") => {
            (t!("可以合并", "Ready to merge"), Tone::Waiting)
        }
        None if doing == "you" => (t!("等你处理", "Waiting for you"), Tone::Waiting),
        None if running => (t!("CI 在跑", "Checks running"), Tone::Running),
        None if s.draft => (t!("草稿", "Draft"), Tone::Muted),
        None => match s.review.as_deref() {
            Some("REVIEW_REQUIRED") => (t!("等 review", "In review"), Tone::Muted),
            Some("APPROVED") => (t!("已批准", "Approved"), Tone::Muted),
            _ => (t!("开着", "Open"), Tone::Muted),
        },
    };
    let mut facts = facts(s, lead);
    // The line leads with it already.
    facts.retain(|(text, _)| text != word);
    Standing {
        state: (word.to_owned(), tone),
        facts,
        doing: on_it(p, lead, now_s),
    }
}

fn at_work(on: Option<Problem>) -> &'static str {
    match on {
        Some(Problem::Ci) => t!("agent 正在修 CI", "Agent is fixing CI"),
        Some(Problem::Conflict) => t!("agent 正在解决冲突", "Agent is resolving conflicts"),
        Some(Problem::Review) => t!("agent 正在按 review 修改", "Agent is addressing the review"),
        None => t!("agent 正在看评论", "Agent is reading the comments"),
    }
}

/// Draft, checks, review and conflicts, without the `lead`.
fn facts(s: &PrStatus, lead: Option<Problem>) -> Vec<Words> {
    let draft = s
        .draft
        .then(|| (t!("草稿", "Draft").to_owned(), Tone::Muted));
    let checks = match s.checks.as_deref() {
        Some("SUCCESS") => Some(t!("CI 过了", "CI passed").to_owned()),
        Some("PENDING" | "EXPECTED") => Some(t!("CI 在跑", "Checks running").to_owned()),
        Some("FAILURE" | "ERROR") | None => None,
        Some(other) => Some(format!("CI {other}")),
    };
    let review = match s.review.as_deref() {
        Some("APPROVED") => Some(t!("已批准", "Approved")),
        Some("REVIEW_REQUIRED") => Some(t!("等 review", "In review")),
        _ => None,
    };
    let merge = (s.mergeable == "MERGEABLE").then(|| t!("没有冲突", "no conflicts"));
    let more = Problem::all(s).into_iter().filter(|p| Some(*p) != lead);
    more.map(|p| (p.word().to_owned(), Tone::Caution))
        .chain(draft)
        .chain(checks.map(|c| (c, Tone::Muted)))
        .chain(review.map(|r| (r.to_owned(), Tone::Muted)))
        .chain(merge.map(|m| (m.to_owned(), Tone::Muted)))
        .collect()
}

fn on_it(p: &Pr, lead: Option<Problem>, now_s: i64) -> Option<Words> {
    let (text, tone) = match p.doing.state.as_str() {
        "told" => (
            t!(
                "已告诉 agent，它现在没在动",
                "an agent was told, but is idle"
            ),
            Tone::Caution,
        ),
        "you" if lead.is_some() => (t!("等你处理", "waiting for you"), Tone::Waiting),
        "nobody" => (t!("没有 agent 在处理", "no agent is on it"), Tone::Muted),
        // Its agent's changes are on the PR: the next look is the reviewer's.
        "watching" if p.doing.about.as_deref() == Some("review") => (
            t!("改好了，等审阅者再看", "changed, waiting for the reviewer"),
            Tone::Muted,
        ),
        "watching" if p.source_state.as_deref().is_some_and(|s| s != "ok") => {
            let seen = p.polled_at.as_deref().and_then(unix_seconds);
            let ago = seen.map(|at| ago(now_s - at)).unwrap_or_default();
            return Some((
                tf!(
                    "没读到最新的，这是 {ago}的状态",
                    "not up to date, as of {ago}"
                ),
                Tone::Caution,
            ));
        }
        _ => return None,
    };
    Some((text.to_owned(), tone))
}

/// Why a finished task did not become a PR, in a few words; its card has all of it.
pub(super) fn why_failed(reason: &str) -> String {
    let low = reason.to_lowercase();
    let offline = [
        "could not resolve host",
        "error connecting to",
        "timed out",
        "failed to connect",
        "dial tcp",
    ];
    if offline.iter().any(|w| low.contains(w)) {
        return t!("连不上 GitHub", "can't reach GitHub").to_owned();
    }
    let line = reason.lines().find(|l| !l.trim().is_empty());
    let line = line.unwrap_or_default().trim();
    let said = ["fatal: ", "error: ", "remote: "]
        .iter()
        .find_map(|p| line.strip_prefix(p));
    said.unwrap_or(line).to_owned()
}
