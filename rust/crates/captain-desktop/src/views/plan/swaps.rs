//! Another option of a decision (`compare.rs`): the person picks it, and it goes to the plan's
//! writer at once, as a comment on that decision (Luke 12/24: no collecting, no button to send).
//! What was picked is read from those comments, so it holds on every page and after a restart. Only
//! a pick that did not reach the daemon yet is kept here (`picks.rs`). Until the plan has the
//! option, nobody approves the one the person turned down.

use captain_client::CallOptions;
use gpui_kit::Context;
use serde::{Deserialize, Serialize};

use super::actions::{Action, comment, comment_node, reply};
use super::anchor::quote_at;
use super::data::{Comment, Thread};
use super::model::{bar, can_comment};
use super::page::PlanPage;
use super::parts::{Decision, What};
use crate::{t, tf};

/// A pick on its way.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Pick {
    question: Option<String>,
    from: String,
    to: String,
    #[serde(skip)]
    going: Going,
}

#[derive(Clone, Copy, Default, PartialEq)]
enum Going {
    #[default]
    Waiting,
    /// Sent, and not read back yet.
    Sent,
    /// Refused or no daemon, at this many connects: it goes again after the next.
    Failed(u64),
}

/// What the person last picked for a decision.
pub(super) struct Chosen {
    pub name: String,
    /// Which option of the plan it is now, 0 being the plan's own. `None`: the plan dropped it.
    pub side: Option<usize>,
    pub stand: Stand,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Stand {
    /// The daemon did not take it.
    Failed,
    /// With the writer, or on the way there.
    Handed,
    Answered,
}

/// The comment that says it. The leader reads it, and the page reads the pick back from it.
fn words(from: &str, to: &str) -> String {
    tf!(
        "改用「{to}」，不用「{from}」",
        "Go with “{to}” instead of “{from}”"
    )
}

/// (instead of, the option picked) in a comment, in either language: it may have been switched.
fn read(body: &str) -> Option<(&str, &str)> {
    let zh = ("改用「", "」，不用「", "」"); // lang: as-is
    let en = ("Go with “", "” instead of “", "”");
    // With no place of its own on the page the comment has the question above.
    let line = body.trim().lines().last()?;
    [zh, en].into_iter().find_map(|(before, between, after)| {
        let (to, from) = line
            .strip_prefix(before)?
            .strip_suffix(after)?
            .split_once(between)?;
        Some((from, to))
    })
}

/// Whether a decision asked `question`, or had both options where it asks nothing, is `d`. "Add it
/// or not" has the same options each time, so the question counts first.
fn is_of(d: &Decision, question: Option<&str>, from: &str, to: &str) -> bool {
    match (&d.question, question) {
        (Some(q), Some(of)) => q.trim() == of.trim(),
        (None, _) => d.sides().iter().any(|s| s.name == from || s.name == to),
        (Some(_), None) => false,
    }
}

/// The person's last pick for `d` in the comments: its thread, the option, whether it is answered.
fn said<'a>(d: &Decision, threads: &'a [Thread]) -> Option<(&'a Thread, &'a str, bool)> {
    let picks = |t: &'a Thread| {
        let first = t.comments.first().map_or("", |c| c.body.as_str());
        let question = first.split_once('\n').map_or(t.quote.as_str(), |(q, _)| q);
        let mine = |c: &&Comment| c.author == "user";
        t.comments.iter().filter(mine).filter_map(move |c| {
            let (from, to) = read(&c.body)?;
            is_of(d, Some(question), from, to).then_some((c.created_at.as_str(), t, to))
        })
    };
    let (_, t, to) = threads.iter().flat_map(picks).max_by_key(|(at, ..)| *at)?;
    let answered = t.comments.last().is_some_and(|c| c.author != "user");
    Some((t, to, answered))
}

impl Pick {
    fn is_for(&self, d: &Decision) -> bool {
        is_of(d, self.question.as_deref(), &self.from, &self.to)
    }
}

impl PlanPage {
    pub(super) fn chosen(&self, d: &Decision) -> Option<Chosen> {
        let (name, stand) = match self.picks.iter().rfind(|p| p.is_for(d)) {
            Some(p) if matches!(p.going, Going::Failed(_)) => (p.to.as_str(), Stand::Failed),
            Some(p) => (p.to.as_str(), Stand::Handed),
            None => match said(d, &self.data.threads)? {
                (_, to, true) => (to, Stand::Answered),
                (_, to, false) => (to, Stand::Handed),
            },
        };
        Some(Chosen {
            name: name.to_owned(),
            side: d.sides().iter().position(|s| s.name == name),
            stand,
        })
    }

    /// Which option of `d` is on: the plan's own unless the person picked another it still has.
    pub(super) fn picked(&self, d: &Decision) -> usize {
        self.chosen(d).and_then(|c| c.side).unwrap_or(0)
    }

    /// Why nothing approves now: the plan does not have an option the person picked, and approving
    /// would start the one they turned down.
    pub(super) fn held(&self) -> Option<String> {
        let parts = self.parts()?;
        let off = parts.decisions.iter().filter_map(|d| {
            let c = self.chosen(d)?;
            (c.side.is_some_and(|k| k > 0)).then_some(c)
        });
        let c = off.max_by_key(|c| c.stand == Stand::Answered)?;
        let name = &c.name;
        Some(if c.stand == Stand::Answered {
            tf!(
                "你选的「{name}」还没写进计划。看看负责人的回答；不换了就选回推荐的，然后就能批准",
                "The plan does not have “{name}”, which you picked. See the leader’s answer, or pick the recommended option again to approve"
            )
        } else {
            tf!(
                "你选的「{name}」写进计划后才能批准",
                "You can approve once the plan has “{name}”, which you picked"
            )
        })
    }

    /// Whether options can be picked: while the plan is a draft that an agent wrote, also when the
    /// agent is changing it.
    pub(super) fn can_pick(&self) -> bool {
        let draft = self.data.root().is_some_and(|r| r.phase == "draft");
        draft && can_comment(&self.data) && bar(&self.data).is_none_or(|b| b.can_send_back)
    }

    /// Option `k` of `d`, sent at once.
    pub(super) fn pick(&mut self, d: &Decision, k: usize, cx: &mut Context<Self>) {
        // One that never left counts for nothing now.
        self.picks
            .retain(|p| p.going == Going::Sent || !p.is_for(d));
        let sides = d.sides();
        let Some(to) = sides.get(k).map(|s| s.name.to_owned()) else {
            return;
        };
        let on = self.chosen(d).map(|c| c.name);
        if to != on.clone().unwrap_or_else(|| d.choice.clone()) {
            self.picks.push(Pick {
                question: d.question.clone(),
                from: on.unwrap_or_else(|| d.choice.clone()),
                to,
                going: Going::Waiting,
            });
        }
        self.send_picks(cx);
        cx.notify();
    }

    /// Sends what did not go yet, and forgets what the comments have by now. Of one decision only
    /// the first goes: the comments must end with the last one picked.
    pub(super) fn send_picks(&mut self, cx: &mut Context<Self>) {
        let Some(parts) = self.parts().filter(|_| !self.picks.is_empty()) else {
            return;
        };
        let decisions = parts.decisions.clone();
        let connects = self.store.read(cx).data().connects;
        for (i, d) in decisions.iter().enumerate() {
            while let Some(at) = self.picks.iter().position(|p| p.is_for(d)) {
                let p = &self.picks[at];
                let has = said(d, &self.data.threads);
                if has.is_some_and(|(_, to, _)| to == p.to) {
                    self.picks.remove(at);
                    continue;
                }
                let goes = match p.going {
                    Going::Waiting => true,
                    Going::Failed(then) => connects > then,
                    Going::Sent => false,
                };
                if goes && let Some(a) = self.pick_action(i, p) {
                    self.picks[at].going = Going::Sent;
                    self.send_pick(self.picks[at].clone(), &a, cx);
                }
                break;
            }
        }
        let here = |p: &Pick| decisions.iter().any(|d| p.is_for(d));
        if let Some(gone) = self.picks.iter().find(|p| !here(p)).map(|p| p.to.clone()) {
            self.picks.retain(here);
            let text = tf!(
                "「{gone}」没有发出去：计划里已经没有这个决定了",
                "“{gone}” was not sent: the plan no longer has that decision"
            );
            self.say((text, true), cx);
        }
    }

    /// On the question, or on the option where there is none; one thread for each decision.
    fn pick_action(&self, i: usize, p: &Pick) -> Option<Action> {
        let d = self.parts()?.decisions.get(i)?;
        let body = words(&p.from, &p.to);
        if let Some((t, ..)) = said(d, &self.data.threads) {
            return reply(t, &body);
        }
        let on = d.sides().iter().position(|s| s.name == p.to);
        let what = match d.question {
            Some(_) => What::Question(i),
            None => What::Side(i, on.unwrap_or(0), super::parts::Cell::Name),
        };
        let doc = self.data.doc.as_ref()?;
        let range = self.doc.range_of(what);
        let quote = range.and_then(|r| quote_at(&self.data, doc, r));
        match (quote, &d.question) {
            (Some(q), _) => comment(&q, &body),
            (None, Some(q)) => comment_node(&self.data.root_id, &format!("{}\n{body}", q.trim())),
            (None, None) => comment_node(&self.data.root_id, &body),
        }
    }

    fn send_pick(&self, p: Pick, a: &Action, cx: &mut Context<Self>) {
        let store = self.store.read(cx);
        let connects = store.data().connects;
        let reply = store.call(a.call.method, &a.call.params, &CallOptions::default(), cx);
        cx.spawn(async move |this, cx| {
            let r = reply.await;
            let _ = this.update(cx, |page, cx| {
                if r.is_ok() {
                    page.spoke(cx);
                    page.reread(cx);
                    return;
                }
                // The line under the decision says so; the page is not read again for it.
                for q in page
                    .picks
                    .iter_mut()
                    .filter(|q| q.to == p.to && q.from == p.from)
                {
                    q.going = Going::Failed(connects);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Under the options of `d`, where the person's pick stands. Nothing once the plan has it.
    pub(super) fn pick_line(&self, d: &Decision) -> Option<String> {
        let c = self.chosen(d)?;
        let (name, own) = (&c.name, &d.choice);
        Some(match (c.stand, c.side) {
            (Stand::Failed, _) => tf!(
                "你选了「{name}」，还没发出去。连上后会自动再发。",
                "You picked “{name}”; it was not sent yet. It goes by itself once connected."
            ),
            (Stand::Handed, _) => tf!(
                "你选了「{name}」，已经交给负责人。",
                "You picked “{name}”. The leader has it."
            ),
            (Stand::Answered, Some(0)) => return None,
            (Stand::Answered, Some(_)) => tf!(
                "你选了「{name}」，负责人回答了，但计划写的还是「{own}」。看右边它的回答；不换了就选回「{own}」。",
                "You picked “{name}”. The leader answered, but the plan still says “{own}”. See its answer at the right, or pick “{own}” again."
            ),
            (Stand::Answered, None) => tf!(
                "你选的「{name}」已经不在计划里了，看右边负责人的回答。",
                "The plan no longer has “{name}”, which you picked. See the leader’s answer at the right."
            ),
        })
    }

    /// What marks the plan's own option of `d`.
    pub(super) fn own_mark(&self, d: &Decision) -> &'static str {
        if self.chosen(d).is_some_and(|c| c.side == Some(0)) {
            t!("你选的", "Your pick")
        } else {
            t!("推荐", "Recommended")
        }
    }
}

#[cfg(test)]
#[path = "swaps_tests.rs"]
mod tests;
