//! The amber "计划等你批准" bar across the top of the plan tab (TUI review card, #138): the only amber
//! on the page, because it is the one thing waiting on the person.

use gpui_kit::component::{Disableable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, Div, SharedString, TestSupportExt as _, div, relative};

use super::actions::Action;
use super::model::{Bar, bar, open_line};
use super::page::PlanPage;
use super::round::{Round, Stage};
use super::round_bar::bar_head;
use crate::ui::parts;
use crate::ui::tone::Tone;
use crate::{t, tf};

/// The page's approve key (`approve.rs`), shown on the approve button.
const APPROVE_KEY: &str = if cfg!(target_os = "macos") {
    "cmd-enter"
} else {
    "ctrl-enter"
};

/// A line of this many characters fits beside the buttons in most windows.
const SHORT: usize = 40;

fn say_checking(lines: &mut Vec<String>) {
    // Nothing for the person to do yet, so no colour asks them to.
    let head = t!(
        "计划还在检查，先不用你批准",
        "The plan is being checked; no need to approve yet"
    );
    head.clone_into(&mut lines[0]);
    lines.insert(
        1,
        t!(
            "检查完按钮就能点；检查出的问题由负责人处理",
            "The button works once the check is done; the leader deals with what it finds"
        )
        .to_owned(),
    );
}

impl PlanPage {
    /// A plan check still reading this tree: the daemon refuses approval until it reports (#806),
    /// so the bar says so instead of offering a button that fails.
    pub(super) fn checking(&self, cx: &Context<Self>) -> bool {
        self.store.read(cx).data().plan_checking(&self.data.root_id)
    }

    /// Its leader is still changing the plan: right after an answer the bar offered the old plan for
    /// approval, with no word of the change under way (Mac mini 12/22).
    pub(super) fn reworking(&self, cx: &Context<Self>) -> bool {
        self.store.read(cx).data().plan_in_work(&self.data.root_id)
    }

    /// The questions shown under the bar: only while the plan is a draft. Once it runs, the task
    /// page has them.
    pub(super) fn questions(&self, cx: &Context<Self>) -> usize {
        let draft = self.data.root().is_some_and(|r| r.phase == "draft");
        if draft || self.data.review().is_some() {
            self.asks.read(cx).cards(cx).len()
        } else {
            0
        }
    }

    pub(super) fn bar(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let checking = self.checking(cx);
        let round = self.round(cx).filter(|_| !checking);
        let Some(mut b) = bar(&self.data) else {
            return self.bar_without_plan(round.as_ref(), checking, cx);
        };
        let stage = round.as_ref().map(|r| r.stage);
        // Approving now would start a plan its leader is about to replace.
        let approving = self.approving(cx);
        let at_work = self.reworking(cx) || stage == Some(Stage::Working);
        // A comment on its way, or sent and not read back yet, changes the plan too.
        let on_its_way = stage == Some(Stage::Handing) || self.data.own_comments() < self.commented;
        let wait = checking || at_work || on_its_way || approving;
        if checking {
            say_checking(&mut b.lines);
        }
        if let Some(r) = &round {
            // The round counts them, and says how each stands.
            let open = open_line(&self.data);
            b.lines.retain(|l| Some(l) != open.as_ref());
            b.lines.splice(0..1, self.round_lines(r, cx));
        }
        if approving {
            t!("已批准，马上开始", "Approved, starting now").clone_into(&mut b.lines[0]);
        } else if self.reworking(cx) && !checking && stage != Some(Stage::Working) {
            t!(
                "负责人还在改这份计划，它停下来后就能批准",
                "The leader is still changing this plan; you can approve once it stops"
            )
            .clone_into(&mut b.lines[0]);
        }
        // While its writer is at work there is more to come.
        let stopped = stage == Some(Stage::Stopped);
        let news = if wait { None } else { self.news(cx) };
        // What it said when it handed the plan in is about the plan before these changes.
        if (at_work || on_its_way) && !checking {
            b.note = None;
            b.moved = None;
        }
        // The news says it better.
        let moved = b.moved.take().filter(|_| news.is_none());
        // Else the round says it.
        let unmet = self.held().filter(|_| !wait);
        if !wait && round.is_none() {
            // "Awaits your approval" over a pick that holds it back said two things at once.
            let picked = unmet.is_some().then(|| {
                t!(
                    "你选的还没写进计划，先不能批准",
                    "What you picked is not in the plan yet, so it cannot be approved"
                )
                .to_owned()
            });
            if let Some(head) = picked.or_else(|| self.news_head()) {
                b.lines[0] = head;
            }
        }
        let no = wait || unmet.is_some();
        if let Some(why) = unmet {
            b.lines.insert(1, why);
        }
        let asked = self.questions(cx);
        if asked > 0 && !checking {
            b.lines.insert(1, asked_line(asked, wait));
        }
        let tone = if at_work && !checking && !approving {
            Tone::Running
        } else if wait {
            Tone::Muted
        } else {
            Tone::Waiting
        };
        let tone = tone.hsla(cx);
        let said = b.lines.iter().chain(&b.note).chain(&moved).cloned();
        let label = said.collect::<Vec<_>>().join("\n");
        let (words, more) = self.words(
            &b,
            news,
            moved,
            bar_head(b.lines[0].clone(), wait, tone),
            cx,
        );
        Some(
            h_flex()
                .id("plan-bar")
                .test_support()
                .aria_label(SharedString::from(label))
                .w_full()
                .flex_none()
                // A long note scrolls in here: in a small window it left no room for the plan (P18).
                .max_h(relative(0.4))
                .px_5()
                .py_3()
                .gap_4()
                .bg(tone.opacity(0.08))
                .border_b_1()
                .border_color(tone)
                .child(words)
                .children(more.then(|| self.more_button(cx)))
                .children(stopped.then(|| Self::go_on_button(cx)))
                .child(Self::main_button(
                    b.approve.clone(),
                    no || self.just_changed(),
                    cx,
                ))
                .into_any_element(),
        )
    }

    /// What the bar says under its first line, and whether there is more of it than shows.
    fn words(
        &self,
        b: &Bar,
        news: Option<AnyElement>,
        moved: Option<String>,
        head: AnyElement,
        cx: &Context<Self>,
    ) -> (AnyElement, bool) {
        // What stands in the way comes first; how many comments are open, the list at the right says.
        let open = open_line(&self.data);
        let lines = b.lines.iter().skip(1).cloned();
        let (counted, first): (Vec<_>, Vec<_>) = lines.partition(|l| Some(l) == open.as_ref());
        let brief = first
            .first()
            .cloned()
            .or_else(|| self.news_brief().filter(|_| news.is_some()))
            .or_else(|| counted.first().cloned())
            .or_else(|| b.note.clone())
            .or_else(|| moved.clone());
        let cut = brief
            .as_ref()
            .is_some_and(|l| l.contains('\n') || l.chars().count() > SHORT);
        let several = first.len() + counted.len() + usize::from(moved.is_some()) > 1;
        let more = cut || several || news.is_some() || b.note.is_some();
        let all = self.bar_open && more;
        let words = v_flex()
            .id("plan-bar-text")
            .flex_1()
            .max_h_full()
            .overflow_y_scroll()
            // Long lines wrap here; the buttons keep their size and stay on screen.
            .min_w_0()
            .gap_1()
            .child(head)
            .children(brief.filter(|_| !all).map(|l| {
                let l = SharedString::from(l.replace('\n', " "));
                div()
                    .id("plan-bar-brief")
                    .test_support()
                    .aria_label(l.clone())
                    .text_sm()
                    .truncate()
                    .child(l)
            }))
            .when(all, |d| {
                d.children(first.into_iter().chain(counted).map(small))
                    .children(news)
                    .children(b.note.clone().map(|n| {
                        small(n)
                            .id("plan-note")
                            .test_support()
                            .text_color(Tone::Muted.hsla(cx))
                    }))
                    .children(moved.map(small))
            });
        (words.into_any_element(), more)
    }

    /// The bar grew with every round of comments, to a third of the window (Mac mini 12/24): it says
    /// two lines, and the rest after a click.
    fn more_button(&self, cx: &Context<Self>) -> AnyElement {
        let label = if self.bar_open {
            t!("收起", "Show less")
        } else {
            t!("展开", "Show more")
        };
        parts::quiet("plan-bar-more", label)
            .flex_none()
            .on_click(cx.listener(|p, _, _, cx| {
                p.bar_open = !p.bar_open;
                cx.notify();
            }))
            .into_any_element()
    }

    /// Sent back, or never handed in: without a word here the page looked abandoned while the leader
    /// worked on it (Mac mini 12/22), or after it had stopped.
    fn bar_without_plan(
        &self,
        round: Option<&Round>,
        checking: bool,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let asked = self.questions(cx);
        if checking {
            return None;
        }
        if self.reworking(cx) && round.is_none_or(|r| r.stage != Stage::Working) {
            let line = t!(
                "负责人正在写这份计划，写好会交给你批准",
                "The leader is working on this plan and will hand it to you for approval"
            );
            return Some(Self::standing_bar(&[line.to_owned()], Stage::Working, cx));
        }
        let round = round?;
        // Its cards are right below, with their own buttons.
        if round.stage == Stage::Stopped && asked > 0 {
            return None;
        }
        Some(Self::standing_bar(
            &self.round_lines(round, cx),
            round.stage,
            cx,
        ))
    }

    /// 批准并开始.
    fn main_button(approve: Action, wait: bool, cx: &mut Context<Self>) -> AnyElement {
        parts::with_keys(
            "plan-approve-keys",
            parts::primary("plan-approve", t!("批准并开始", "Approve and start"))
                .disabled(wait)
                .on_click(cx.listener(move |p, ev, _, cx| {
                    p.approve_pressed(approve.clone(), ev, cx);
                })),
            t!(
                "批准这份计划，开始跑",
                "Approve this plan and start the run"
            ),
            parts::key(APPROVE_KEY),
        )
        .into_any_element()
    }
}

fn small(line: String) -> Div {
    div().text_sm().child(line)
}

fn asked_line(asked: usize, wait: bool) -> String {
    if wait {
        tf!(
            "还有 {asked} 个问题等你回答，就在下面",
            "Still waiting for your answer, below: {asked}"
        )
    } else {
        tf!(
            "还有 {asked} 个问题等你回答，就在下面；现在批准，就按计划现在写的开始",
            "Still waiting for your answer, below: {asked}. Approve now and it starts as the plan is written"
        )
    }
}
