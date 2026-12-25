//! What stands above the task table: how many tasks there are, and the picture of what waits for
//! what. The page draws it as a row of its own: when the picture grows out of sight, the tasks below
//! it stay where they are.

use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Context, TestSupportExt as _, Window, div};

use super::super::sections::{Section, holds};
use super::map::graph;
use super::map_layout::place;
use super::rows::TaskRow;
use super::says::tasks_and_steps;
use super::view::TaskTable;
use crate::ui::diagram::clickable;
use crate::ui::tone::Tone;
use crate::{t, tf};

/// What a click on a task in the picture does.
type Go = std::rc::Rc<dyn Fn(&str, &mut Window, &mut App)>;

impl TaskTable {
    pub fn head(&self, go: Go, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let muted = Tone::Muted.hsla(cx);
        let count = match tasks_and_steps(&self.data) {
            (0, _) => Some(
                t!(
                    "不拆成小任务，由一个 agent 做完",
                    "Not split: one agent does it all"
                )
                .to_owned(),
            ),
            (n, 0 | 1) => Some(tf!("{n} 个任务", "{n} in all")),
            (n, steps) => Some(tf!(
                "{n} 个任务，分 {steps} 步做完",
                "{n} in all, in {steps} steps"
            )),
        };
        v_flex()
            .w_full()
            .gap_1()
            .child(
                h_flex()
                    .gap_3()
                    .items_baseline()
                    .child(
                        div()
                            .text_base()
                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                            .child(t!("要做的事", "Tasks")),
                    )
                    .children(count.map(|c| div().text_sm().text_color(muted).child(c)))
                    .children(self.check_all_box(cx)),
            )
            .children(self.map(go, window, cx))
            .into_any_element()
    }

    /// Under the row of the part that the page is about: which tasks elsewhere wait for it, and what
    /// waits for what inside.
    pub(super) fn band(
        &self,
        r: &TaskRow,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.heads(r) {
            return None;
        }
        let page = Section::Part(r.id.clone());
        let inside: Vec<TaskRow> = self
            .rows
            .iter()
            .filter(|x| holds(&self.data, &page, &x.id))
            .cloned()
            .collect();
        let waiting: Vec<&TaskRow> = self
            .rows
            .iter()
            .filter(|x| !inside.iter().any(|i| i.id == x.id))
            .filter(|x| x.after.iter().any(|a| inside.iter().any(|i| i.id == a.id)))
            .collect();
        let chips = (!waiting.is_empty()).then(|| {
            h_flex()
                .id("plan-part-waited-for")
                .test_support()
                .flex_wrap()
                .gap_1()
                .text_xs()
                .text_color(Tone::Muted.hsla(cx))
                .child(t!("别的部分在等它：", "Other parts wait for it:"))
                .children(
                    waiting
                        .iter()
                        .map(|w| chip(&w.number, &w.title, w.part, cx)),
                )
        });
        let tasks: Vec<TaskRow> = inside.into_iter().filter(|x| x.id != r.id).collect();
        let picture = graph(&self.data, &tasks).map(|(graph, ids)| {
            let table = cx.entity().downgrade();
            let pick: crate::ui::diagram::Pick = std::rc::Rc::new(move |i, _, cx| {
                if let Some(id) = ids.get(i) {
                    let _ = table.update(cx, |t, cx| t.point_at(id, cx));
                }
            });
            clickable("plan-part-map", &graph, place, &pick, window, cx)
        });
        Some(
            v_flex()
                .w_full()
                .px_2()
                .py_2()
                .gap_2()
                .children(chips)
                .children(picture)
                .into_any_element(),
        )
    }

    fn map(&self, go: Go, window: &mut Window, cx: &mut App) -> Option<AnyElement> {
        let (graph, ids) = graph(&self.data, &self.rows)?;
        let pick: crate::ui::diagram::Pick = std::rc::Rc::new(move |i, window, cx| {
            if let Some(id) = ids.get(i) {
                go(id, window, cx);
            }
        });
        let hint = if self.only.is_some() {
            t!(
                "从左往右做，同一列可以同时做。点一个任务，看它那一部分。",
                "Left to right; tasks in one column can run at the same time. Click a task to see its part."
            )
        } else {
            t!(
                "从左往右做，同一列可以同时做。点一个任务，跳到下面它那一行。",
                "Left to right; tasks in one column can run at the same time. Click a task to go to its row."
            )
        };
        let picture = clickable("plan-map", &graph, place, &pick, window, cx);
        Some(
            v_flex()
                .w_full()
                .gap_1()
                .pb_2()
                .child(div().text_xs().text_color(Tone::Muted.hsla(cx)).child(hint))
                .child(
                    div()
                        .w_full()
                        .rounded_lg()
                        .border_1()
                        .border_color(Tone::Border.hsla(cx))
                        .child(picture),
                )
                .into_any_element(),
        )
    }
}

/// Another task by number and name, the number in the colour of its part.
pub(super) fn chip(number: &str, title: &str, part: Option<u8>, cx: &App) -> gpui_kit::Div {
    h_flex()
        .gap_1()
        .px_1p5()
        .rounded_md()
        .bg(Tone::Surface.hsla(cx))
        .min_w_0()
        .text_color(Tone::Text.hsla(cx))
        .child(
            div()
                .flex_none()
                .when_some(part, |d, p| d.text_color(Tone::Part(p).hsla(cx)))
                .child(number.to_owned()),
        )
        .child(div().min_w_0().child(title.to_owned()))
}
