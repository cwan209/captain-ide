//! A plan in parts on the page (approved 12/22): the goal large, the decisions (`compare.rs`), the
//! tasks, the risks, and the person's own words folded at the end.

use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, Div, FontWeight, SharedString, TestSupportExt as _, div};

use super::document::Row;
use super::page::PlanPage;
use super::parts::{Parts, What};
use super::sections::{Section, decided_for, holds};
use super::table::rows::children;
use crate::ui::tone::Tone;
use crate::{t, tf};

pub(super) fn heading(text: &'static str) -> AnyElement {
    div()
        .pt_4()
        .text_base()
        .font_weight(FontWeight::SEMIBOLD)
        .child(text)
        .into_any_element()
}

pub(super) fn card(cx: &Context<PlanPage>) -> Div {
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

    /// The rows of one section of a plan with several parts.
    fn section_rows(&self, p: &Parts, section: &Section) -> Vec<Row> {
        let here: Vec<Row> = (0..p.decisions.len())
            .filter(|i| match decided_for(&self.data, p, *i) {
                Some(id) => holds(&self.data, section, &id),
                None => *section == Section::Overview,
            })
            .map(Row::Decision)
            .collect();
        let mut rows = Vec::new();
        if *section == Section::Overview {
            rows.push(Row::Goal);
            rows.extend(self.mockup_row());
            if p.opening.as_ref().is_some_and(super::opening::has_more) {
                rows.push(Row::Opening);
            }
            rows.push(Row::TasksHead);
        } else {
            rows.push(Row::Tasks);
        }
        if !here.is_empty() {
            rows.push(Row::Decisions);
            rows.extend(here);
        }
        if *section == Section::Overview {
            rows.extend(self.after_decisions(p));
            rows.extend(self.brief_rows());
        }
        rows
    }

    /// The risks and the notes.
    fn after_decisions(&self, p: &Parts) -> Vec<Row> {
        let mut rows = Vec::new();
        if !p.risks.is_empty() {
            rows.push(Row::Risks);
            rows.extend((0..p.risks.len()).map(Row::Risk));
        }
        if self.doc.find(What::Notes).is_some() {
            rows.push(Row::Notes);
            rows.extend(self.doc.all(What::Notes).map(Row::Piece));
        }
        rows
    }

    pub(super) fn part_rows(&self, p: &Parts) -> Vec<Row> {
        if let Some(section) = self.section() {
            return self.section_rows(p, &section);
        }
        // What there is to do comes before what to choose: a decision about work the person has not
        // read of yet made no sense (Luke 12/24).
        let mut rows = vec![Row::Goal];
        rows.extend(self.mockup_row());
        if p.opening.as_ref().is_some_and(super::opening::has_more) {
            rows.push(Row::Opening);
        }
        rows.extend([Row::TasksHead, Row::Tasks]);
        // One agent does it all: its brief and done-when are the work, so they stand here.
        let whole = self.is_whole();
        if whole {
            rows.extend(self.brief_rows());
        }
        if !p.decisions.is_empty() {
            rows.push(Row::Decisions);
            rows.extend((0..p.decisions.len()).map(Row::Decision));
        }
        rows.extend(self.after_decisions(p));
        if !whole {
            rows.extend(self.brief_rows());
        }
        rows
    }

    /// A plan without subtasks.
    fn is_whole(&self) -> bool {
        children(&self.data, &self.data.root_id).is_empty()
    }

    fn brief_rows(&self) -> Vec<Row> {
        let mut rows = Vec::new();
        if self.doc.find(What::Brief).is_some() {
            rows.push(Row::Brief);
            if self.brief_open() {
                rows.extend(self.doc.all(What::Brief).map(Row::Piece));
            }
        }
        rows
    }

    /// Whether the person's own words show. A plan without subtasks and an open comment in there
    /// open them, until the person closes them.
    pub(super) fn brief_open(&self) -> bool {
        let mut open = self.talk.iter().filter(|c| !c.settled());
        self.unfolded
            || !self.shut
                && (self.is_whole()
                    || open.any(|c| {
                        let at = c.range.as_ref().map(|r| r.start);
                        at.is_some_and(|at| self.doc.in_brief(at))
                    }))
    }

    /// One part's words, or nothing when the plan leaves it out.
    pub(super) fn part(&self, what: What, cx: &mut Context<Self>) -> Option<AnyElement> {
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
                self.part(What::Background, cx)
                    .map(|b| div().text_sm().child(b)),
            )
            .children(
                self.part(What::Problem, cx)
                    .map(|p| div().max_w(super::opening::READABLE).child(p)),
            )
            .children(
                self.part(What::Facts, cx)
                    .map(|f| div().text_sm().text_color(muted).child(f)),
            )
            .children(self.part(What::BrowserHosts, cx).map(|hosts| {
                h_flex()
                    .id("plan-browser-hosts")
                    .test_support()
                    .gap_1()
                    .text_sm()
                    .child(div().flex_none().text_color(muted).child(t!(
                        "批准后，agent 可以在浏览器里操作",
                        "Once approved, agents may use in the browser:"
                    )))
                    .child(div().flex_1().min_w_0().child(hosts))
            }))
            .children(self.to_decisions(cx))
            .into_any_element()
    }

    /// The decisions stand below the tasks: without a word up here the person would approve a plan
    /// without having seen that there was something to choose.
    fn to_decisions(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let n = self
            .parts()?
            .decisions
            .iter()
            .filter(|d| d.sides().len() > 1)
            .count();
        (n > 0).then(|| {
            h_flex()
                .child(
                    div()
                        .id("plan-to-decisions")
                        .test_support()
                        .text_sm()
                        .cursor_pointer()
                        .underline()
                        .child(tf!(
                            "里面有 {n} 个决定你可以改 ↓",
                            "Decisions you can change: {n} ↓"
                        ))
                        .on_click(cx.listener(|p, _, _, cx| {
                            p.go_to_decision(None, cx);
                        })),
                )
                .into_any_element()
        })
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
