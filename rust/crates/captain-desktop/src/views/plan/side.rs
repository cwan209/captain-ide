//! The comments at the right of the plan, like in a document (Luke 12/24: "need a comments list on
//! the right hand side"): the ones on the whole plan, then in the order of the page. A click goes to
//! the words, a click on the words comes here, and the thread is read and answered in its card. Shut,
//! or with no room beside the text, a narrow rail is left and the list opens over the page.

use std::collections::HashMap;

use gpui_kit::component::{Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, FontWeight, Global, SharedString, TestSupportExt as _, div, px,
};

use super::document::Row;
use super::model::{Card, can_comment};
use super::page::PlanPage;
use super::popover::Pop;
use super::round::Stage;
use super::sections::sections;
use crate::ui::tone::Tone;
use crate::ui::{parts, scroll};
use crate::{t, tf};

/// The list's width, and that of what is left when it is shut.
pub(super) const LIST_W: f32 = 340.;
pub(super) const RAIL_W: f32 = 48.;
/// The text keeps at least this much; the list goes first.
pub(super) const TEXT_W: f32 = 560.;

/// The person shut the list. It belongs to the app: a page is made anew each time they come to it.
#[derive(Default)]
struct Shut(bool);

impl Global for Shut {}

impl PlanPage {
    /// Whether the list shows, beside the text or over it.
    pub(super) fn list_shows(&self, cx: &App) -> bool {
        if self.narrow {
            self.list_over
        } else {
            !cx.try_global::<Shut>().is_some_and(|s| s.0)
        }
    }

    /// What the list or its rail takes from the text.
    pub(super) fn list_takes(&self, cx: &App) -> f32 {
        match (self.has_list(), self.list_shows(cx) && !self.narrow) {
            (false, _) => 0.,
            (_, true) => LIST_W,
            (_, false) => RAIL_W,
        }
    }

    fn has_list(&self) -> bool {
        !self.talk.is_empty() || can_comment(&self.data)
    }

    fn show_list(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.narrow {
            self.list_over = on;
        } else {
            cx.set_global(Shut(!on));
        }
        cx.notify();
    }

    /// Puts the comments in the order of the page, those on the whole plan first. Not by whether they
    /// are settled: reading an answer settles it, and the card went from under the person's eyes.
    pub(super) fn sort_talk(&mut self) {
        let tasks = self.doc.rows.iter().position(|r| *r == Row::Tasks);
        let end = self.doc.rows.len();
        let rows = super::table::rows::rows(&self.data);
        // Only one section is on the page: the others keep their place in the plan.
        let all = sections(&self.data);
        let section = |c: &Card| {
            let of = self.section_of(c)?;
            all.iter().position(|s| *s == of)
        };
        let places: HashMap<String, Option<usize>> = self
            .talk
            .iter()
            .map(|c| (c.id.clone(), section(c)))
            .collect();
        let mut talk = std::mem::take(&mut self.talk);
        talk.sort_by_key(|c| {
            let part = places.get(&c.id).copied().flatten();
            let thread = self.data.threads.iter().find(|t| t.id == c.id);
            let about = thread.map(|t| &t.task_id);
            if let Some(r) = &c.range {
                return (1, part, self.doc.row_at(r.start).unwrap_or(end), r.start);
            }
            if c.loose || c.orphaned {
                return (2, None, end, 0);
            }
            if about == Some(&self.data.root_id) {
                return (0, None, 0, 0);
            }
            let row = rows.iter().position(|r| Some(&r.id) == about);
            (1, part, tasks.unwrap_or(end), row.unwrap_or(usize::MAX))
        });
        self.talk = talk;
    }

    fn is_open(&self, c: &Card) -> bool {
        matches!(&self.pop, Some(Pop::Thread(id)) if *id == c.id)
    }

    /// Whether the open thread is in the list, not in a box at its words.
    pub(super) fn thread_in_list(&self, cx: &App) -> bool {
        matches!(self.pop, Some(Pop::Thread(_))) && self.list_shows(cx)
    }

    /// The cards the list shows now, and how many settled ones it folds away.
    fn listed(&self) -> (Vec<&Card>, usize) {
        let folded = |c: &Card| c.settled() && !self.is_open(c);
        let (mut shown, settled): (Vec<&Card>, Vec<&Card>) =
            self.talk.iter().partition(|c| !folded(c));
        let n = settled.len();
        if self.settled_open {
            shown.extend(settled);
        }
        (shown, n)
    }

    /// Brings the open thread's card into the list's window.
    pub(super) fn reveal_card(&self) {
        if let Some(Pop::Thread(id)) = &self.pop {
            self.reveal(id);
        }
    }

    pub(super) fn reveal(&self, thread: &str) {
        let (shown, _) = self.listed();
        // The settled ones come after their own line.
        let line = |c: &Card| usize::from(c.settled() && !self.is_open(c));
        if let Some((i, c)) = shown.iter().enumerate().find(|(_, c)| c.id == thread) {
            self.list_scroll.scroll_to_item(i + line(c));
        }
    }

    /// (all in words, how many wait for the person or their writer)
    fn count(&self) -> (String, usize) {
        let open = self.talk.iter().filter(|c| !c.resolved).count();
        let new = self.new_answers();
        let words = [
            Some(t!("评论", "Comments").to_owned()),
            (open > 0).then(|| tf!("{open} 条没解决", "{open} open")),
            (new > 0).then(|| tf!("{new} 条新回答", "new answers: {new}")),
        ];
        let words = words.into_iter().flatten().collect::<Vec<_>>().join(" · ");
        (words, self.talk.iter().filter(|c| !c.settled()).count())
    }

    /// Where a comment stands, for one that is not settled.
    pub(super) fn stand(&self, c: &Card, stage: Option<Stage>) -> Option<(&'static str, Tone)> {
        if c.new_answer {
            return Some((t!("新回答", "New answer"), Tone::Running));
        }
        if c.resolved || c.orphaned {
            return None;
        }
        let mine = c.comments.last()?.0 == self.data.author("user");
        Some(match (mine, stage) {
            (false, _) => (t!("已回答", "Answered"), Tone::Muted),
            (_, Some(Stage::Handing)) => (t!("正在交过去", "Being handed over"), Tone::Muted),
            (_, Some(Stage::Working)) => (t!("正在处理", "Being worked on"), Tone::Running),
            (_, Some(Stage::Stopped)) => {
                (t!("停住了，没回答", "Stopped, no answer"), Tone::Waiting)
            }
            (_, None) => (t!("还没回答", "No answer yet"), Tone::Muted),
        })
    }

    /// The list beside the text, over it, or its rail.
    pub(super) fn side(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.has_list() {
            return None;
        }
        if !self.list_shows(cx) {
            return Some(self.rail(cx));
        }
        if !self.narrow {
            return Some(self.list(cx));
        }
        let over = div()
            .id("plan-list-over")
            .absolute()
            .top_0()
            .right_0()
            .h_full()
            .occlude()
            .shadow_lg()
            .child(self.list(cx));
        Some(over.into_any_element())
    }

    fn rail(&self, cx: &mut Context<Self>) -> AnyElement {
        let (words, n) = self.count();
        let label = if n > 0 {
            format!("💬 {n}")
        } else {
            "💬".into()
        };
        v_flex()
            .w(px(RAIL_W))
            .flex_none()
            .h_full()
            .items_center()
            .pt_4()
            .gap_2()
            .border_l_1()
            .border_color(Tone::Border.hsla(cx))
            .bg(Tone::Surface.hsla(cx))
            .child(
                div()
                    .id("plan-comments-count")
                    .test_support()
                    .aria_label(SharedString::from(words.clone()))
                    .child(
                        parts::secondary("plan-list-open", label, cx)
                            .xsmall()
                            .tooltip(words)
                            .on_click(cx.listener(|p, _, _, cx| p.show_list(true, cx))),
                    ),
            )
            .children(self.whole_button("+", cx))
            .into_any_element()
    }

    fn list(&self, cx: &mut Context<Self>) -> AnyElement {
        let stage = self.round(cx).map(|r| r.stage);
        let (shown, settled) = self.listed();
        let cut = shown.iter().position(|c| c.settled() && !self.is_open(c));
        let (open, done) = shown.split_at(cut.unwrap_or(shown.len()));
        let none = self.talk.is_empty().then(|| {
            div().text_xs().text_color(Tone::Muted.hsla(cx)).child(t!(
                "在计划里选中文字就能评论，也可以评论整份计划。写计划的 agent 会马上回答，回答接在你的评论下面。",
                "Select words in the plan to comment, or comment on the whole plan. The agent that wrote it answers at once, under your comment."
            ))
        });
        let cards = |all: &[&Card], cx: &mut Context<Self>| -> Vec<AnyElement> {
            let mut out = Vec::new();
            for c in all {
                out.push(self.card(c, self.stand(c, stage), cx));
            }
            out
        };
        let open = cards(open, cx);
        let done = cards(done, cx);
        let area = v_flex()
            .id("plan-column-list")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.list_scroll)
            .px_4()
            .pb_4()
            .gap_3()
            .children(open)
            .children((settled > 0).then(|| self.settled_line(settled, cx)))
            .children(done);
        v_flex()
            .id("plan-column")
            .test_support()
            .w(px(LIST_W))
            .flex_none()
            .h_full()
            .border_l_1()
            .border_color(Tone::Border.hsla(cx))
            .bg(Tone::Surface.hsla(cx))
            .child(
                v_flex()
                    .flex_none()
                    .p_4()
                    .gap_2()
                    .child(self.list_head(cx))
                    .children(none)
                    .children(self.loose_notice(cx)),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .child(scroll::with_bar(area, &self.list_scroll)),
            )
            .into_any_element()
    }

    /// The last notice, while no box carries it.
    fn loose_notice(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.pop.is_some() {
            return None;
        }
        self.notice_line(cx)
    }

    fn list_head(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (words, n) = self.count();
        let label = t!("评论整份计划", "Comment on the whole plan");
        v_flex()
            .gap_2()
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        div()
                            .id("plan-comments-count")
                            .test_support()
                            .aria_label(SharedString::from(words.clone()))
                            .flex_1()
                            .min_w_0()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(words),
                    )
                    .child(
                        parts::quiet("plan-list-shut", "»")
                            .xsmall()
                            .tooltip(t!("收起评论", "Hide the comments"))
                            .on_click(cx.listener(|p, _, _, cx| p.show_list(false, cx))),
                    ),
            )
            .child(
                h_flex()
                    .gap_2()
                    .children(self.whole_button(label, cx))
                    .child(div().flex_1())
                    .children((n > 0).then(|| Self::steps(cx))),
            )
    }

    fn settled_line(&self, n: usize, cx: &mut Context<Self>) -> AnyElement {
        let mark = if self.settled_open { "▾" } else { "▸" };
        let label = tf!("{mark} 已解决 {n} 条", "{mark} Resolved: {n}");
        h_flex()
            .child(
                parts::quiet("plan-settled", label)
                    .xsmall()
                    .on_click(cx.listener(|p, _, _, cx| {
                        p.settled_open = !p.settled_open;
                        cx.notify();
                    })),
            )
            .into_any_element()
    }
}
