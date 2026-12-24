//! The contents of a plan with several parts, at the left of the page: what there is in all, and a
//! click shows one part of it (`sections.rs`).

use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, Context, Div, FontWeight, ListOffset, SharedString, TestSupportExt as _, Window,
    div, px,
};

use super::data::PlanNode;
use super::document::Row;
use super::model::Card;
use super::page::PlanPage;
use super::parts::What;
use super::sections::{Section, of_decision, of_task, part_of, parts, sections};
use super::table::rows::{TaskRow, rows};
use super::table::{RowDrag, WaitDrag};
use crate::ui::marks;
use crate::ui::tone::Tone;
use crate::{t, tf};

/// The contents with every task named, and with the parts alone.
pub(super) const WIDE: f32 = 264.;
const SLIM: f32 = 148.;

impl PlanPage {
    /// The section on the page; `None` when the plan is one page. A part that is gone leaves the
    /// overview.
    pub(super) fn section(&self) -> Option<Section> {
        self.parts().filter(|_| !self.source)?;
        let all = sections(&self.data);
        let kept = all.iter().find(|s| **s == self.chosen).cloned();
        (!all.is_empty()).then(|| kept.unwrap_or_default())
    }

    /// Shows a section from its top. Nothing happens on a plan that is one page, or when it shows.
    pub(super) fn choose(&mut self, to: Section, cx: &mut Context<Self>) {
        if self.section().is_none_or(|now| now == to) {
            return;
        }
        self.chosen = to;
        self.split = None;
        self.lay_out(cx);
        // The first and the last row have more room around them: others than before.
        self.doc.list.remeasure_items(0..self.doc.rows.len());
        self.doc.list.scroll_to(ListOffset::default());
        self.highlights_stale = true;
        cx.notify();
    }

    /// A first subtask makes a part of a task that was in none, and a part that loses its last one
    /// is none any more: the page goes with the task. It fell back to the overview, away from what
    /// the person was editing (12/24).
    pub(super) fn stay_with_tasks(&mut self, cx: &mut Context<Self>) {
        let now = |id: &str| {
            let there = self.data.live().any(|n| n.id == id);
            there.then(|| of_task(&self.data, id))
        };
        let to = match (&self.chosen, &self.split) {
            (Section::Part(id), _) => now(id),
            (Section::Rest, Some(id)) => now(id).filter(|s| matches!(s, Section::Part(_))),
            _ => None,
        };
        if let Some(to) = to.filter(|to| *to != self.chosen) {
            // An agent that plans a part anew takes its tasks out before it puts others in.
            let back = match &self.chosen {
                Section::Part(id) if to == Section::Rest => Some(id.clone()),
                _ => None,
            };
            self.choose(to, cx);
            self.split = back;
        }
    }

    /// The section with what a comment is about.
    pub(super) fn section_of(&self, c: &Card) -> Option<Section> {
        let Some(at) = &c.range else {
            let t = self.data.threads.iter().find(|t| t.id == c.id)?;
            return Some(of_task(&self.data, &t.task_id));
        };
        let (What::Question(i) | What::About(i) | What::Why(i) | What::Side(i, ..)) =
            self.doc.what_at(at.start)?
        else {
            return Some(Section::Overview);
        };
        Some(of_decision(&self.data, self.parts()?, i))
    }

    /// Shows a decision, or the first one.
    pub(super) fn go_to_decision(&mut self, i: Option<usize>, cx: &mut Context<Self>) {
        let first = i.unwrap_or(0);
        if let Some(p) = self.parts() {
            let to = of_decision(&self.data, p, first);
            self.choose(to, cx);
        }
        let row = i.map_or(Row::Decisions, Row::Decision);
        self.doc.go_to(&row, px(0.));
        cx.notify();
    }

    /// What the contents take from the text.
    pub(super) fn contents_take(&self) -> f32 {
        match (self.section(), self.wide_contents) {
            (None, _) => 0.,
            (_, true) => WIDE,
            (_, false) => SLIM,
        }
    }

    pub(super) fn contents(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let now = self.section()?;
        let all = rows(&self.data);
        let mut list = v_flex().w_full().gap_1().p_3().child(self.entry(
            &Section::Overview,
            &now,
            None,
            overview(self.wide_contents, cx),
            cx,
        ));
        for (i, part) in parts(&self.data) {
            let id = Section::Part(part.id.clone());
            let inner = self.part_entry(i + 1, part, &all, cx);
            list = list.child(self.entry(&id, &now, part_of(&self.data, &part.id), inner, cx));
        }
        if sections(&self.data).contains(&Section::Rest) {
            let inner = v_flex()
                .gap_1()
                .child(
                    div()
                        .font_weight(FontWeight::MEDIUM)
                        .child(t!("其他任务", "Other tasks")),
                )
                .children(self.tasks_in(&Section::Rest, &all, cx));
            list = list.child(self.entry(&Section::Rest, &now, None, inner, cx));
        }
        let width = if self.wide_contents { WIDE } else { SLIM };
        Some(
            div()
                .id("plan-contents")
                .test_support()
                .aria_label(t!("计划目录", "Contents of the plan"))
                .w(px(width))
                .flex_none()
                .h_full()
                .overflow_y_scroll()
                .border_r_1()
                .border_color(Tone::Border.hsla(cx))
                .text_sm()
                .child(list.children(self.decision_entries(cx)))
                .into_any_element(),
        )
    }

    /// One section: a click shows it. The one that shows has a frame in the colour of its part.
    fn entry(
        &self,
        section: &Section,
        now: &Section,
        part: Option<u8>,
        inner: Div,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id: SharedString = match section {
            Section::Overview => "plan-go-overview".into(),
            Section::Part(id) => format!("plan-go-{id}").into(),
            Section::Rest => "plan-go-rest".into(),
        };
        let own = Tone::Part(part.unwrap_or_default()).hsla(cx);
        let (line, fill) = match part {
            Some(_) => (own, own.opacity(0.16)),
            None => (Tone::Muted.hsla(cx), Tone::Selected.hsla(cx)),
        };
        let open = self.talk.iter().filter(|c| !c.resolved && !c.loose);
        let talk = open
            .filter(|c| self.section_of(c).as_ref() == Some(section))
            .count();
        let changed = self.marks_in(section);
        let to = section.clone();
        let onto = match section {
            Section::Part(id) => Some(id.clone()),
            _ => None,
        };
        let entry = div()
            .id(id)
            .test_support()
            .w_full()
            .px_2()
            .py_2()
            .rounded_md()
            .border_1()
            .border_color(gpui_kit::transparent_black())
            .cursor_pointer()
            .map(|d| {
                if section == now {
                    d.border_color(line).bg(fill)
                } else {
                    d.hover(|s| s.bg(Tone::Selected.hsla(cx)))
                }
            })
            .child(inner)
            .children((talk > 0).then(|| {
                div()
                    .pt_1()
                    .text_xs()
                    .text_color(Tone::Muted.hsla(cx))
                    .child(tf!("{talk} 条评论没解决", "Open comments: {talk}"))
            }))
            .children((changed > 0).then(|| {
                div()
                    .pt_1()
                    .text_xs()
                    .text_color(Tone::Muted.hsla(cx))
                    .child(tf!("改过 {changed} 处", "Changed: {changed}"))
            }))
            .on_click(cx.listener(move |p, _, _, cx| p.choose(to.clone(), cx)));
        match onto {
            Some(id) => Self::takes_drops(entry, id, cx).into_any_element(),
            None => entry.into_any_element(),
        }
    }

    fn part_entry(
        &self,
        number: usize,
        n: &PlanNode,
        all: &[TaskRow],
        cx: &mut Context<Self>,
    ) -> Div {
        let own = Tone::Part(part_of(&self.data, &n.id).unwrap_or_default()).hsla(cx);
        v_flex()
            .gap_1()
            .child(
                h_flex()
                    .items_start()
                    .gap_2()
                    .text_color(own)
                    .font_weight(FontWeight::MEDIUM)
                    .child(number.to_string())
                    .child(div().min_w_0().child(n.title.clone())),
            )
            .children(self.tasks_in(&Section::Part(n.id.clone()), all, cx))
    }

    /// The tasks of a section, and which tasks of other parts they wait for.
    fn tasks_in(
        &self,
        section: &Section,
        all: &[TaskRow],
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        if !self.wide_contents {
            return Vec::new();
        }
        let muted = Tone::Muted.hsla(cx);
        let mine = all.iter().filter(|r| {
            of_task(&self.data, &r.id) == *section && *section != Section::Part(r.id.clone())
        });
        let colour = |part: Option<u8>| part.map_or(muted, |p| Tone::Part(p).hsla(cx));
        let lines: Vec<(String, Div)> = mine
            .map(|r| {
                let far = r.after.iter().filter(|a| a.part != r.part);
                let far: Vec<_> = far
                    .map(|a| div().text_color(colour(a.part)).child(a.number.clone()))
                    .collect();
                let line = h_flex()
                    .items_start()
                    .gap_2()
                    .child(
                        div()
                            .flex_none()
                            .text_color(colour(r.part))
                            .child(r.number.clone()),
                    )
                    .child(
                        h_flex()
                            .min_w_0()
                            .flex_wrap()
                            .gap_x_1()
                            .child(div().min_w_0().child(r.title.clone()))
                            .when(!far.is_empty(), |d| {
                                d.child(
                                    h_flex()
                                        .gap_1()
                                        .text_xs()
                                        .text_color(muted)
                                        .child(t!("· 等", "· after"))
                                        .children(far),
                                )
                            }),
                    );
                (r.id.clone(), line)
            })
            .collect();
        lines
            .into_iter()
            .map(|(id, line)| {
                let to = id.clone();
                let line = div()
                    .id(SharedString::from(format!("plan-go-{id}")))
                    .test_support()
                    .w_full()
                    .rounded_sm()
                    .hover(Styled::underline)
                    .child(line)
                    .on_click(cx.listener(move |p, _, window, cx| {
                        // Not also the click on its part, which would go back to the top.
                        cx.stop_propagation();
                        p.go_to_task_soon(&to, window, cx);
                    }));
                Self::takes_drops(line, id, cx).into_any_element()
            })
            .collect()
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

    /// A row of the table dropped on a task here moves there or waits for it: the other parts have
    /// no rows on the page.
    fn takes_drops<E: InteractiveElement>(el: E, id: String, cx: &mut Context<Self>) -> E {
        let (onto, wait) = (id.clone(), id);
        el.drag_over::<RowDrag>(|s, _, _, cx| s.bg(Tone::Selected.hsla(cx)))
            .drag_over::<WaitDrag>(|s, _, _, cx| s.bg(Tone::Selected.hsla(cx)))
            .on_drop(cx.listener(move |p, d: &RowDrag, _, cx| {
                cx.stop_propagation();
                p.table.update(cx, |t, cx| t.moved_onto(d, &onto, cx));
            }))
            .on_drop(cx.listener(move |p, d: &WaitDrag, _, cx| {
                cx.stop_propagation();
                p.table.update(cx, |t, cx| t.waits_for(d, &wait, cx));
            }))
    }

    /// Every decision, with what is recommended.
    fn decision_entries(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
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
                let pick = (d.question.is_some() && self.wide_contents)
                    .then(|| tf!("推荐：{}", "Recommended: {}", d.choice));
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
                .mt_2()
                .pt_3()
                .gap_1()
                .border_t_1()
                .border_color(Tone::Border.hsla(cx))
                .child(head)
                .children(lines)
                .into_any_element(),
        )
    }
}

fn overview(wide: bool, cx: &gpui_kit::App) -> Div {
    let what = t!(
        "为什么做、现在怎样、改完怎样",
        "Why, how it works today and after"
    );
    v_flex()
        .child(
            div()
                .font_weight(FontWeight::MEDIUM)
                .child(t!("总览", "Overview")),
        )
        .children(wide.then(|| div().text_xs().text_color(Tone::Muted.hsla(cx)).child(what)))
}
