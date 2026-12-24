//! Where the plan's writer is with what the person said about it: on its way, being worked on, or
//! left lying. After Luke's comments the page showed the old plan and he could not tell whether the
//! new one was still being written (12/24). Platform-free; `round_bar.rs` draws it.

use super::actions::{Action, action};
use super::data::{PlanData, ReviewAsk, Thread};
use crate::store::model::{Data, ago, unix_seconds};
use crate::{t, tf};
use serde_json::json;

/// Until the writer's turn shows, after something was handed to it.
const GRACE: i64 = 30;
/// A turn that ended this lately may be one of several.
const REST: i64 = 10;
/// The writer's last answer still belongs to the turn it is in.
const LAST_WORDS: i64 = 120;
/// Comments quoted in the message that sets a stopped writer going again.
const QUOTED: usize = 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    /// Handed over a moment ago: the writer has not begun.
    Handing,
    Working,
    /// Its turn is over with some of it left undone, or it ended before it handed the plan in.
    Stopped,
}

/// What the writer has to deal with now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Round {
    pub stage: Stage,
    /// Threads the person wrote in, and how many of them have an answer.
    pub comments: usize,
    pub answered: usize,
    /// The plan was sent back and has not been handed in again.
    pub sent_back: bool,
    /// When the person last said something it has, in seconds since 1970.
    pub said_at: i64,
}

/// The run that writes the plan, as the store has it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Writer {
    pub at_work: bool,
    /// No leader ever wrote on it: Quoll does.
    pub captain: bool,
    /// When it last gave a sign of itself.
    pub signal_at: Option<i64>,
    /// When it ended, with nobody in its place.
    pub ended_at: Option<i64>,
}

impl Writer {
    #[must_use]
    pub fn of(d: &Data, root: &str) -> Self {
        let leader = d.node(root).and_then(|n| n.leader_run_id.as_ref());
        let run = leader.and_then(|id| d.runs.get(id));
        let live = run.filter(|r| r.ended_at.is_none());
        Self {
            // Without a leader the plan is Quoll's to change.
            at_work: match live {
                Some(r) => r.at_work(),
                None => crate::views::captain::chat::reports_working(d),
            },
            captain: leader.is_none(),
            signal_at: live
                .and_then(|r| r.last_signal_at.as_deref())
                .and_then(unix_seconds),
            ended_at: run
                .and_then(|r| r.ended_at.as_deref())
                .and_then(unix_seconds),
        }
    }
}

/// When the person last wrote in the thread and, if somebody else has the last word, when that was.
fn said(t: &Thread) -> Option<(i64, Option<i64>)> {
    let asked = t.comments.iter().rev().find(|c| c.author == "user")?;
    let last = t.comments.last().filter(|c| c.author != "user");
    Some((
        unix_seconds(&asked.created_at)?,
        last.and_then(|c| unix_seconds(&c.created_at)),
    ))
}

/// The review the person answered with changes to make, while no newer one is open.
#[must_use]
pub fn sent_back(d: &PlanData) -> Option<&ReviewAsk> {
    let last = d.answered.iter().max_by_key(|a| &a.created_at)?;
    let approved = last.answer.as_deref() == Some("approved");
    (d.review().is_none() && !approved).then_some(last)
}

/// `None` when the writer has nothing of the person's: they said nothing, or all is answered.
#[must_use]
pub fn round(d: &PlanData, writer: Writer, now: i64) -> Option<Round> {
    let root = d.root()?;
    if root.phase != "draft" || !root.live() || root.intent == "blocked" {
        return None;
    }
    let back = sent_back(d).and_then(|a| unix_seconds(a.answered_at.as_deref()?));
    // Nobody answers one on a task that was deleted since.
    let here = d.threads.iter().filter(|t| d.node(&t.task_id).is_some());
    let (open, done): (Vec<_>, Vec<_>) = here
        .filter(|t| !t.resolved() || t.comments.last().is_some_and(|c| c.author != "user"))
        .filter_map(said)
        .partition(|(_, answer)| answer.is_none());

    // Each goes over as it is written; sent back, the plan takes every open one along.
    let waiting = open.len();
    let handed = open.iter().map(|(at, _)| *at).max().max(back);

    let newest = handed.or_else(|| done.iter().map(|(at, _)| *at).max());
    let answers = done.iter().filter_map(|(_, answer)| *answer);
    let answered = answers.clone().filter(|at| Some(*at) >= newest).count();
    let finishing = answers.max().is_some_and(|at| now - at < LAST_WORDS);

    let stage = if handed.is_some() {
        let began = handed.is_some_and(|at| now - at >= GRACE);
        let rests = writer.signal_at.is_none_or(|at| now - at >= REST);
        if writer.at_work {
            Stage::Working
        } else if began && rests {
            Stage::Stopped
        } else {
            Stage::Handing
        }
    } else if writer.at_work && answered > 0 && finishing {
        Stage::Working
    } else if d.review().is_none() && writer.ended_at.is_some_and(|at| now - at >= REST) {
        // Stopped by the person while it wrote the plan: nothing in the app set it going again
        // (exploratory HS157, 12/24).
        Stage::Stopped
    } else {
        return None;
    };
    Some(Round {
        stage,
        comments: waiting + answered,
        answered,
        sent_back: back.is_some(),
        said_at: newest.unwrap_or(now),
    })
}

impl Round {
    /// What the bar says: the state, then what there is to know about it.
    #[must_use]
    pub fn lines(&self, writer: &Writer, now: i64) -> Vec<String> {
        let who = if writer.captain {
            t!("Quoll ", "Quoll")
        } else {
            t!("负责人", "The leader")
        };
        let to = if writer.captain { " Quoll" } else { who };
        let n = self.comments;
        let left = n - self.answered;
        let when = ago(now - self.said_at);
        // Stopped, the first line says what is left.
        let told = (self.answered > 0 && left > 0 && self.stage != Stage::Stopped).then(|| {
            tf!(
                "已回答 {} 条，还有 {left} 条",
                "Answered: {}, still to go: {left}",
                self.answered
            )
        });
        // Every answer is there, and it said for some seconds that it was at work on them.
        if self.stage == Stage::Working && !self.sent_back && left == 0 {
            return vec![
                tf!(
                    "你的 {n} 条评论都回答了，{who}正在收尾",
                    "Your comments have answers ({n}); {who} is finishing"
                ),
                t!("它停下来后就能批准", "You can approve once it stops").to_owned(),
            ];
        }
        let head = match (self.stage, self.sent_back, n) {
            (Stage::Working, true, 0) => tf!(
                "{who}正在按你的要求改计划",
                "{who} is changing the plan as you asked"
            ),
            (Stage::Working, true, _) => tf!(
                "{who}正在按你的要求和 {n} 条评论改计划",
                "{who} is changing the plan as you asked, with your comments ({n})"
            ),
            (Stage::Working, false, _) => tf!(
                "{who}正在按你的 {n} 条评论改计划",
                "{who} is changing the plan for your comments ({n})"
            ),
            (Stage::Handing, true, _) => {
                t!("正在把你的要求交过去", "Handing over what you asked for").to_owned()
            }
            (Stage::Handing, false, _) if left == 0 => {
                t!("正在让负责人接着写计划", "Telling the leader to go on").to_owned()
            }
            (Stage::Handing, false, _) => tf!(
                "正在把你的 {n} 条评论交给{to}",
                "Handing over your comments ({n})"
            ),
            (Stage::Stopped, true, _) => tf!(
                "{who}停下来了，改好的计划还没交上来",
                "{who} stopped and has not handed in the changed plan"
            ),
            (Stage::Stopped, false, _) if left == 0 => tf!(
                "{who}停下来了，计划还没交上来",
                "{who} stopped and has not handed in the plan"
            ),
            (Stage::Stopped, false, _) => tf!(
                "{who}停下来了，你还有 {left} 条评论没回答",
                "{who} stopped with comments of yours unanswered ({left})"
            ),
        };
        let more = match self.stage {
            Stage::Working => tf!(
                "{when}你发的。改好了会提醒你，改完才能批准",
                "You wrote {when}. You are told when it is done, and can approve then"
            ),
            Stage::Handing => return vec![head],
            // It may have stopped half-way through a change.
            Stage::Stopped if !self.sent_back && left > 0 => t!(
                "点「让它继续」接着改；现在批准，就按计划现在写的开始",
                "“Let it go on” has it carry on; approve now and it starts as the plan is written"
            )
            .to_owned(),
            Stage::Stopped => t!(
                "点「让它继续」，它会接着原来的对话做",
                "“Let it go on” has it carry on from where it was"
            )
            .to_owned(),
        };
        [Some(head), told, Some(more)]
            .into_iter()
            .flatten()
            .collect()
    }
}

/// Sets a stopped writer going again: told what it left undone, or a new leader when there is none.
#[must_use]
pub fn go_on(d: &PlanData, leader: Option<&str>) -> Action {
    let label = t!("让它继续", "Let it go on");
    let ok = t!(
        "已让负责人接着改计划",
        "The leader was told to go on with the plan"
    );
    let open = d
        .threads
        .iter()
        .filter(|t| !t.resolved() && t.comments.last().is_some_and(|c| c.author == "user"));
    let mut text = Vec::new();
    if let Some(note) = sent_back(d).and_then(|a| a.answer.as_deref()) {
        text.push(format!(
            "The user sent this plan back and still waits for the changed one. Their note:\n{note}"
        ));
    }
    let said: Vec<String> = open
        .filter_map(|t| {
            let body = &t.comments.last()?.body;
            Some(format!("- {}: {}", t.id, body.replace('\n', " ")))
        })
        .take(QUOTED)
        .collect();
    if !said.is_empty() {
        text.push(format!(
            "These comments of the user on the plan have no answer yet:\n{}\nAct on each, then answer in its \
             thread (capi comment reply <id> --body \"...\") and resolve it (capi comment resolve <id>).",
            said.join("\n")
        ));
    }
    if sent_back(d).is_some() {
        text.push(format!(
            "When the plan is ready, run `capi plan submit {} --note \"<what you changed>\"`. Do not approve it yourself.",
            d.root_id
        ));
    } else if d.review().is_none() {
        // In the person's words: the task's page lists it among what they asked for.
        text.push(
            t!(
                "接着写这份计划，写好了交上来等我批准。",
                "Go on with this plan, and hand it in for my approval when it is ready."
            )
            .to_owned(),
        );
    }
    let text = text.join("\n\n");
    match leader {
        Some(run) => action(label, ok, "run.send", json!({"id": run, "text": text})),
        None => action(
            label,
            ok,
            "run.start",
            json!({"taskId": d.root_id, "role": "leader", "brief": text}),
        ),
    }
}

#[cfg(test)]
#[path = "round_tests.rs"]
mod tests;
