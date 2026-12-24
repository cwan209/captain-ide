//! What stands above the task table: how many tasks there are, and the picture of what waits for
//! what. The page draws it as a row of its own: when the picture grows out of sight, the tasks below
//! it stay where they are.

use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Window, div};

use super::map::graph;
use super::map_layout::place;
use super::says::tasks_and_steps;
use super::view::TaskTable;
use crate::ui::diagram::clickable;
use crate::ui::tone::Tone;
use crate::{t, tf};

/// What a click on a task in the picture does.
type Go = std::rc::Rc<dyn Fn(&str, &mut Window, &mut App)>;

impl TaskTable {
    pub fn head(&self, go: Go, window: &mut Window, cx: &mut App) -> AnyElement {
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
                    .children(count.map(|c| div().text_sm().text_color(muted).child(c))),
            )
            .children(self.map(go, window, cx))
            .into_any_element()
    }

    fn map(&self, go: Go, window: &mut Window, cx: &mut App) -> Option<AnyElement> {
        let (graph, ids) = graph(&self.data, &self.rows)?;
        let pick: crate::ui::diagram::Pick = std::rc::Rc::new(move |i, window, cx| {
            if let Some(id) = ids.get(i) {
                go(id, window, cx);
            }
        });
        let hint = t!(
            "从左往右做，同一列可以同时做。点一个任务，跳到下面它那一行。",
            "Left to right; tasks in one column can run at the same time. Click a task to go to its row."
        );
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
