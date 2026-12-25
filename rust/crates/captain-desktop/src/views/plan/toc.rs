//! The ways through a plan with several parts, one of which shows at a time (`sections.rs`): what the
//! tree beside it (`beside.rs`), a comment or a decision under the tree brings up.

use gpui_kit::component::v_flex;
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, Context, FontWeight, ListOffset, SharedString, TestSupportExt as _, Window, div, px,
};

use super::document::Row;
use super::model::Card;
use super::page::PlanPage;
use super::parts::{Decision, What};
use super::sections::{Section, decided_for, holds, of_task, page_of, parts, sections};
use crate::tf;
use crate::ui::marks;
use crate::ui::tone::Tone;

impl PlanPage {
    /// The section on the page: any task, or the overview; `None` when all of the plan is on one
    /// page. A task that is gone leaves the overview.
    pub(super) fn section(&self) -> Option<Section> {
        if !self.in_sections() {
            return None;
        }
        if let Section::Part(id) = &self.chosen
            && page_of(&self.data, id) == self.chosen
        {
            return Some(self.chosen.clone());
        }
        (!sections(&self.data).is_empty()).then_some(Section::Overview)
    }

    /// Whether one task can show alone: not in the plan's source, one written as free text, or ways
    /// to split the work, which are read side by side.
    pub(super) fn in_sections(&self) -> bool {
        !self.source && self.parts().is_some() && !parts(&self.data).is_empty()
    }

    /// Shows a section from its top. Nothing happens on a plan that is one page, or when it shows.
    pub(super) fn choose(&mut self, to: Section, cx: &mut Context<Self>) {
        if !self.in_sections() || self.section().unwrap_or_default() == to {
            return;
        }
        self.mark_section(&to, cx);
        self.chosen = to;
        self.split = None;
        self.lay_out(cx);
        // The first and the last row have more room around them: others than before.
        self.doc.list.remeasure_items(0..self.doc.rows.len());
        self.doc.list.scroll_to(ListOffset::default());
        self.highlights_stale = true;
        cx.notify();
    }

    /// The page goes with the task on it: one moved under another task stays the page, and
    /// the first subtask of all, which divides a plan that was one page, brings up its own part.
    /// The page fell back to the overview, away from what the person was editing (12/24).
    pub(super) fn stay_with_tasks(&mut self, cx: &mut Context<Self>) {
        let id = match (&self.chosen, &self.split) {
            (Section::Part(id), _) | (Section::Overview, Some(id)) => id,
            (Section::Overview, None) => return,
        };
        if self.data.live().any(|n| n.id == *id) {
            self.choose(page_of(&self.data, id), cx);
        }
    }

    /// The task a comment is about: the root for one about the whole plan.
    pub(super) fn task_of(&self, c: &Card) -> Option<String> {
        let Some(at) = &c.range else {
            let t = self.data.threads.iter().find(|t| t.id == c.id)?;
            return Some(t.task_id.clone());
        };
        let about = self.doc.what_at(at.start)?;
        let of = match about {
            What::Question(i) | What::About(i) | What::Why(i) | What::Side(i, ..) => {
                decided_for(&self.data, self.parts()?, i)
            }
            _ => None,
        };
        Some(of.unwrap_or_else(|| self.data.root_id.clone()))
    }

    /// The top-level section with what a comment is about.
    pub(super) fn section_of(&self, c: &Card) -> Option<Section> {
        Some(of_task(&self.data, &self.task_of(c)?))
    }

    /// The page of a task, or the overview; the page that shows stays when the task is on it.
    pub(super) fn bring_up(&mut self, id: Option<&str>, cx: &mut Context<Self>) {
        let Some(now) = self.section() else {
            return; // All of the plan is on the page.
        };
        let id = id.unwrap_or(&self.data.root_id).to_owned();
        if now == Section::Overview || !holds(&self.data, &now, &id) {
            self.choose(page_of(&self.data, &id), cx);
        }
    }

    /// Shows a decision, or the first one.
    pub(super) fn go_to_decision(&mut self, i: Option<usize>, cx: &mut Context<Self>) {
        let first = i.unwrap_or(0);
        let of = self.parts().map(|p| decided_for(&self.data, p, first));
        if let Some(of) = of {
            self.bring_up(of.as_deref(), cx);
        }
        let row = i.map_or(Row::Decisions, Row::Decision);
        self.doc.go_to(&row, px(0.));
        cx.notify();
    }

    /// Goes to a task's row, once more on the next frame if the table was not drawn yet.
    pub(super) fn go_to_task_soon(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.go_to_task(id, cx) {
            let id = id.to_owned();
            cx.on_next_frame(window, move |p, _, cx| {
                p.go_to_task(&id, cx);
            });
        }
    }

    fn standing(&self, d: &Decision) -> String {
        // Said "recommended" after the person had picked another (run with real Claude 12/24).
        match self.chosen(d) {
            Some(c) => tf!("你选的：{}", "Your pick: {}", c.name),
            None => tf!("推荐：{}", "Recommended: {}", d.choice),
        }
    }

    /// Every decision, with what the person picked, or else what is recommended.
    pub(super) fn decision_entries(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let all = &self.parts()?.decisions;
        if all.is_empty() {
            return None;
        }
        let muted = Tone::Muted.hsla(cx);
        let n = all.len();
        let head = div()
            .px_2()
            .font_weight(FontWeight::MEDIUM)
            .child(tf!("{n} 个决定", "Decisions: {n}"));
        let lines: Vec<_> = all
            .iter()
            .enumerate()
            .map(|(i, d)| {
                let name = d.question.as_ref().unwrap_or(&d.choice);
                let pick = d.question.is_some().then(|| self.standing(d));
                div()
                    .id(SharedString::from(format!("plan-go-decision-{i}")))
                    .test_support()
                    .w_full()
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .cursor_pointer()
                    .hover(|s| s.bg(Tone::Selected.hsla(cx)))
                    .child(marks::styled(name, cx))
                    .children(pick.map(|p| {
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child(marks::styled(&p, cx))
                    }))
                    .on_click(cx.listener(move |p, _, _, cx| p.go_to_decision(Some(i), cx)))
            })
            .collect();
        Some(
            v_flex()
                .p_3()
                .gap_1()
                .border_t_1()
                .border_color(Tone::Border.hsla(cx))
                .child(head)
                .children(lines)
                .into_any_element(),
        )
    }
}
