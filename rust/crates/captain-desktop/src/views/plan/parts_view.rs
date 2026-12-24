//! A plan in parts on the page (approved 12/22): the goal large, each decision with its reason and
//! a few lines of code, the tasks, the risks, and the person's own words folded at the end.

use gpui_kit::component::{Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, Div, FontWeight, SharedString, TestSupportExt as _, div};

use super::document::Row;
use super::page::PlanPage;
use super::parts::{Decision, Parts, What};
use crate::ui::parts;
use crate::ui::tone::Tone;
use crate::{t, tf};

/// Longer code starts folded: a few lines help to decide, a screen of them is a wall again.
const CODE_LINES: usize = 8;

pub(super) fn heading(text: &'static str) -> AnyElement {
    div()
        .pt_4()
        .text_base()
        .font_weight(FontWeight::SEMIBOLD)
        .child(text)
        .into_any_element()
}

fn card(cx: &Context<PlanPage>) -> Div {
    v_flex()
        .w_full()
        .gap_1()
        .px_4()
        .py_3()
        .rounded_lg()
        .border_1()
        .border_color(Tone::Border.hsla(cx))
}

impl PlanPage {
    /// The plan's parts, when its text still says what they say.
    pub(super) fn parts(&self) -> Option<&Parts> {
        self.doc.find(What::Goal)?;
        self.data.doc.as_ref()?.plan.as_ref()?.parts.as_ref()
    }

    pub(super) fn part_rows(&self, p: &Parts) -> Vec<Row> {
        // What there is to do comes before what to choose: a decision about work the person has not
        // read of yet made no sense (Luke 12/24).
        let mut rows = vec![Row::Goal, Row::Tasks];
        if !p.decisions.is_empty() {
            rows.push(Row::Decisions);
            rows.extend((0..p.decisions.len()).map(Row::Decision));
        }
        if !p.risks.is_empty() {
            rows.push(Row::Risks);
            rows.extend((0..p.risks.len()).map(Row::Risk));
        }
        if self.doc.find(What::Notes).is_some() {
            rows.push(Row::Notes);
            rows.extend(self.doc.all(What::Notes).map(Row::Piece));
        }
        if self.doc.find(What::Brief).is_some() {
            rows.push(Row::Brief);
            if self.brief_open() {
                rows.extend(self.doc.all(What::Brief).map(Row::Piece));
            }
        }
        rows
    }

    /// Whether the person's own words show. An open comment in there opens them, until the person
    /// closes them.
    pub(super) fn brief_open(&self) -> bool {
        let mut open = self.talk.iter().filter(|c| !c.resolved);
        self.unfolded
            || !self.shut
                && open.any(|c| {
                    let at = c.range.as_ref().map(|r| r.start);
                    at.is_some_and(|at| self.doc.in_brief(at))
                })
    }

    /// One part's words, or nothing when the plan leaves it out.
    fn part(&self, what: What, cx: &mut Context<Self>) -> Option<AnyElement> {
        Some(self.piece_with(self.doc.find(what)?, |v| v, cx))
    }

    pub(super) fn goal(&self, cx: &mut Context<Self>) -> AnyElement {
        let muted = Tone::Muted.hsla(cx);
        v_flex()
            .id("plan-goal")
            .test_support()
            .gap_2()
            .child(
                div()
                    .text_sm()
                    .text_color(muted)
                    .children(self.part(What::Title, cx)),
            )
            .child(
                div()
                    .text_xl()
                    .font_weight(FontWeight::SEMIBOLD)
                    .children(self.part(What::Goal, cx)),
            )
            .children(
                self.part(What::Facts, cx)
                    .map(|f| div().text_sm().text_color(muted).child(f)),
            )
            .into_any_element()
    }

    pub(super) fn decision(&self, i: usize, cx: &mut Context<Self>) -> AnyElement {
        let muted = Tone::Muted.hsla(cx);
        let Some(d) = self.parts().and_then(|p| p.decisions.get(i)).cloned() else {
            return div().into_any_element();
        };
        let on = self.is_swapped(&d);
        card(cx)
            .id(SharedString::from(format!("plan-decision-{i}")))
            .test_support()
            .when(on, |c| c.border_color(Tone::Caution.hsla(cx)))
            .child(
                h_flex()
                    .items_start()
                    .gap_3()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .font_weight(FontWeight::SEMIBOLD)
                            .when(on, |d| d.opacity(0.5))
                            .children(self.part(What::Choice(i), cx)),
                    )
                    .children(self.swap_button(i, &d, cx)),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(muted)
                    .children(self.part(What::Why(i), cx)),
            )
            // Of the two, the code of the choice that is on.
            .children((!on).then(|| self.code(i, false, &d, cx)).flatten())
            .children(self.part(What::Alternative(i), cx).map(|a| {
                let (label, tone) = if on {
                    (t!("想改成：", "Change to:"), Tone::Text.hsla(cx))
                } else {
                    (t!("另一个选择：", "Alternative:"), muted)
                };
                h_flex()
                    .items_start()
                    .gap_1()
                    .text_sm()
                    .text_color(tone)
                    .child(div().flex_none().child(label))
                    .child(div().min_w_0().child(a))
            }))
            .children(on.then(|| self.code(i, true, &d, cx)).flatten())
            .into_any_element()
    }

    /// 换成…, and back. Only while the plan waits for the person and can go back to its writer.
    fn swap_button(&self, i: usize, d: &Decision, cx: &mut Context<Self>) -> Option<AnyElement> {
        let to = d.alternative.as_deref()?;
        if !self.can_swap(cx) {
            return None;
        }
        let label = if self.is_swapped(d) {
            t!("不改了", "Keep it")
        } else {
            t!("换成另一个", "Switch")
        };
        let choice = d.choice.clone();
        Some(
            parts::secondary(SharedString::from(format!("plan-swap-{i}")), label, cx)
                .xsmall()
                .flex_none()
                .tooltip(tf!("换成「{to}」", "Go with “{to}” instead"))
                .on_click(cx.listener(move |p, _, _, cx| p.swap(&choice, cx)))
                .into_any_element(),
        )
    }

    /// The few lines that show what a choice means, its file above them.
    fn code(
        &self,
        i: usize,
        other: bool,
        d: &Decision,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (what, snippet) = if other {
            (What::OtherCode(i), &d.alternative_snippet)
        } else {
            (What::Code(i), &d.snippet)
        };
        let at = self.doc.find(what)?;
        let snippet = snippet.as_ref()?;
        let lines = snippet.code.lines().count();
        let key = (i, other);
        let all = self.all_code.contains(&key);
        // A button to see one line more is worth less than the line.
        let more = if lines > CODE_LINES + 2 {
            lines - CODE_LINES
        } else {
            0
        };
        let view = self.piece_with(
            at,
            |v| {
                if all || more == 0 {
                    v
                } else {
                    v.max_lines(CODE_LINES)
                }
            },
            cx,
        );
        let muted = Tone::Muted.hsla(cx);
        Some(
            v_flex()
                .w_full()
                .pt_2()
                .gap_1()
                .child(
                    h_flex()
                        .gap_2()
                        .text_xs()
                        .text_color(muted)
                        .children(snippet.path.clone())
                        // Written before the work starts: not the code that will land.
                        .child(t!("大概是这样", "Roughly like this")),
                )
                .child(div().text_sm().child(view))
                .children((more > 0).then(|| {
                    let label = if all {
                        t!("收起", "Show less").to_owned()
                    } else {
                        t!("看全部代码", "Show all the code").to_owned()
                    };
                    let id = SharedString::from(format!("plan-code-{i}-{other}"));
                    div().child(parts::quiet(id, label).xsmall().on_click(cx.listener(
                        move |p, _, _, cx| {
                            if !p.all_code.remove(&key) {
                                p.all_code.insert(key);
                            }
                            cx.notify();
                        },
                    )))
                }))
                .into_any_element(),
        )
    }

    pub(super) fn risk(&self, i: usize, cx: &mut Context<Self>) -> AnyElement {
        let muted = Tone::Muted.hsla(cx);
        let guard = self.part(What::Guard(i), cx).map(|g| {
            h_flex()
                .items_start()
                .gap_1()
                .text_sm()
                .child(div().flex_none().child(t!("对策：", "Guard:")))
                .child(div().min_w_0().child(g))
        });
        card(cx)
            .id(SharedString::from(format!("plan-risk-{i}")))
            .test_support()
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .children(self.part(What::Risk(i), cx)),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(muted)
                    .children(self.part(What::Consequence(i), cx)),
            )
            .children(guard)
            .into_any_element()
    }
}
