//! A decision on the plan page: what is decided and why, then its options side by side (Luke 12/24:
//! no switch between them). Every option answers the same rows in the same order, and is picked in
//! its own column. All of them are on the page at once, so each can be commented on.

use gpui_kit::component::{Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, Context, Div, FontWeight, Pixels, SharedString, TestSupportExt as _, Window, div,
    px, rems,
};

use super::page::PlanPage;
use super::parts::{Cell, Decision, What};
use super::parts_view::{card, heading};
use crate::app::sidebar_width;
use crate::ui::parts;
use crate::ui::text_size::scale;
use crate::ui::tone::Tone;
use crate::{t, tf};

/// The column that names the rows.
const LABEL: f32 = 100.;
/// An option narrower than this, at normal text size, breaks its words up.
const LEAST: f32 = 180.;
/// What the page and the card keep free at the sides.
const EDGES: f32 = 76.;
/// The most options a decision can have.
const MOST: u8 = 4;

/// How many options fit next to each other.
fn abreast(width: f32, scale: f32) -> usize {
    let free = width - EDGES - LABEL * scale;
    let fits = |n: &u8| free >= LEAST * scale * f32::from(*n);
    (2..=MOST).rev().find(fits).map_or(1, usize::from)
}

/// The options of each table, one table under the other when they do not all fit. Four are two and
/// two, never three and one.
fn tables(options: usize, fit: usize) -> Vec<std::ops::Range<usize>> {
    let fit = if options == 4 && fit == 3 {
        2
    } else {
        fit.max(1)
    };
    (0..options)
        .step_by(fit)
        .map(|from| from..(from + fit).min(options))
        .collect()
}

fn row_name(cell: Cell) -> &'static str {
    match cell {
        Cell::Name => "",
        Cell::Does => t!("做法", "What it does"),
        Cell::Pros => t!("好处", "For"),
        Cell::Cons => t!("坏处", "Against"),
        Cell::Effort => t!("工作量", "Effort"),
        Cell::Changes => t!("对计划的影响", "Effect on the plan"),
        Cell::Code => t!("代码", "Code"),
    }
}

const ROWS: [Cell; 6] = [
    Cell::Does,
    Cell::Pros,
    Cell::Cons,
    Cell::Effort,
    Cell::Changes,
    Cell::Code,
];

impl PlanPage {
    /// [`abreast`] for the page as it is now; before it was drawn, for the window less its sidebar.
    pub(super) fn fits(&self, window: &Window) -> usize {
        let text = self.doc.width();
        let width: Pixels = if text == px(0.) {
            window.viewport_size().width - px(sidebar_width::DEFAULT)
        } else {
            text
        };
        abreast(f32::from(width), scale(window))
    }

    /// The heading, and while the plan waits what an approval stands for.
    pub(super) fn decisions(&self, cx: &mut Context<Self>) -> AnyElement {
        let choices = self
            .parts()
            .is_some_and(|p| p.decisions.iter().any(|d| d.sides().len() > 1));
        let note = (choices && self.can_swap(cx)).then(|| {
            div()
                .text_sm()
                .text_color(Tone::Muted.hsla(cx))
                .child(t!(
                    "直接批准，就按推荐的做。选了别的，计划会先交给负责人改，改好再请你批准。",
                    "Approve and the recommended options are used. Pick another and the leader changes the plan first, then asks you again."
                ))
        });
        v_flex()
            .gap_1()
            .child(heading(t!("决定", "Decisions")))
            .children(note)
            .into_any_element()
    }

    pub(super) fn decision(&self, i: usize, cx: &mut Context<Self>) -> AnyElement {
        let muted = Tone::Muted.hsla(cx);
        let Some(d) = self.parts().and_then(|p| p.decisions.get(i)).cloned() else {
            return div().into_any_element();
        };
        let options = d.sides().len();
        let on = self.picked(&d);
        let question = self.part(What::Question(i), cx);
        let about = self.part(What::About(i), cx);
        let why = self.part(What::Why(i), cx).map(|why| {
            let label = (options > 1).then(|| t!("推荐理由：", "Why recommended:"));
            h_flex()
                .items_start()
                .gap_1()
                .text_sm()
                .text_color(muted)
                .children(label.map(|l| div().flex_none().child(l)))
                .child(div().flex_1().min_w_0().child(why))
        });
        let body = if options > 1 {
            v_flex().w_full().gap_3().children(
                tables(options, self.abreast)
                    .into_iter()
                    .map(|shown| self.table_of(i, &d, shown, cx))
                    .collect::<Vec<_>>(),
            )
        } else {
            let name = self.part(What::Side(i, 0, Cell::Name), cx);
            v_flex()
                .w_full()
                .gap_1()
                .child(div().font_weight(FontWeight::SEMIBOLD).children(name))
                .children(self.code(i, 0, &d, cx))
        };
        let picked = d.sides().get(on).filter(|_| on > 0).map(|s| {
            let line = if self.handed.is_some() {
                tf!(
                    "你选了「{}」，已交给负责人改。",
                    "You picked “{}”. The leader is changing the plan.",
                    s.name
                )
            } else if self.unmet(&d) {
                tf!(
                    "你选了「{}」，但交回来的计划没有按它改。可以再交一次，或者改选推荐的。",
                    "You picked “{}”, but the plan came back without it. Send it again, or pick the recommended one.",
                    s.name
                )
            } else {
                tf!(
                    "你选了「{}」。点上面的「交给负责人改」，计划会按它改好再请你批准。",
                    "You picked “{}”. Press “Send the leader changes to make” above: the plan is changed to it and comes back to you.",
                    s.name
                )
            };
            div()
                .id(SharedString::from(format!("plan-picked-{i}")))
                .test_support()
                .text_sm()
                .child(line)
        });
        card(cx)
            .id(SharedString::from(format!("plan-decision-{i}")))
            .test_support()
            .gap_2()
            .children(question.map(|q| div().font_weight(FontWeight::SEMIBOLD).child(q)))
            .children(about.map(|a| div().text_sm().child(a)))
            .child(body)
            .children(self.code_fold(i, &d, cx))
            .children(why)
            .children(picked)
            .into_any_element()
    }

    /// Some of a decision's options as columns. A row that no option answers is left out; one that
    /// only some answer keeps its place in the others, or the columns would no longer line up.
    fn table_of(
        &self,
        i: usize,
        d: &Decision,
        shown: std::ops::Range<usize>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let options = d.sides().len();
        let line = Tone::Border.hsla(cx);
        let columns = tables(options, self.abreast)[0].len();
        let on = self.picked(d);
        let (tint, muted) = (Tone::Selected.hsla(cx), Tone::Muted.hsla(cx));
        let row = |label: &'static str, cells: Vec<AnyElement>, first: bool| {
            let blank = columns - cells.len();
            h_flex()
                .w_full()
                .items_stretch()
                .when(!first, |r| r.border_t_1().border_color(line))
                .child(
                    div()
                        .flex_none()
                        .w(rems(LABEL / 16.))
                        .px_2()
                        .py_2()
                        .text_sm()
                        .text_color(muted)
                        .child(label),
                )
                .children(cells.into_iter().zip(shown.clone()).map(|(cell, k)| {
                    column()
                        .border_l_1()
                        .border_color(line)
                        .when(k == on, |c| c.bg(tint))
                        .child(cell)
                }))
                // An option alone in the last table is as wide as those above it.
                .children((0..blank).map(|_| column()))
                .into_any_element()
        };
        let head: Vec<AnyElement> = shown.clone().map(|k| self.head(i, k, d, cx)).collect();
        let mut rows = vec![row("", head, true)];
        for cell in ROWS {
            if !self.answered(i, options, cell) || cell == Cell::Code && !self.code_shows(i, d) {
                continue;
            }
            let cells = shown
                .clone()
                .map(|k| self.answer(i, k, cell, d, cx))
                .collect();
            rows.push(row(row_name(cell), cells, false));
        }
        v_flex()
            .w_full()
            .rounded_md()
            .border_1()
            .border_color(line)
            .overflow_hidden()
            .children(rows)
            .into_any_element()
    }

    /// An option's name, whether it is the plan's own, and the button that picks it.
    fn head(&self, i: usize, k: usize, d: &Decision, cx: &mut Context<Self>) -> AnyElement {
        let on = self.picked(d) == k;
        let name = self.part(What::Side(i, k, Cell::Name), cx);
        let mark = (k == 0).then(|| {
            div()
                .id(SharedString::from(format!("plan-recommended-{i}")))
                .test_support()
                .flex_none()
                .px_1p5()
                .rounded_md()
                .border_1()
                .border_color(Tone::Muted.hsla(cx))
                .text_xs()
                .child(t!("推荐", "Recommended"))
        });
        let button = self.can_swap(cx).then(|| {
            let label = if on {
                t!("✓ 已选", "✓ Picked")
            } else {
                t!("选这个", "Pick this")
            };
            let d = d.clone();
            parts::choice(
                SharedString::from(format!("plan-pick-{i}-{k}")),
                label,
                on,
                cx,
            )
            .xsmall()
            .flex_none()
            .on_click(cx.listener(move |p, _, _, cx| p.pick(&d, k, cx)))
        });
        v_flex()
            .id(SharedString::from(format!("plan-side-{i}-{k}")))
            .test_support()
            .flex_1()
            // Names of one line and of three: the buttons still stand in a row.
            .justify_between()
            .gap_2()
            .child(div().font_weight(FontWeight::SEMIBOLD).children(name))
            .children((mark.is_some() || button.is_some()).then(|| {
                h_flex()
                    .flex_wrap()
                    .items_end()
                    .gap_2()
                    .children(button)
                    .children(mark)
            }))
            .into_any_element()
    }

    fn answer(
        &self,
        i: usize,
        k: usize,
        cell: Cell,
        d: &Decision,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let said = if cell == Cell::Code {
            self.code(i, k, d, cx)
        } else {
            self.part(What::Side(i, k, cell), cx)
                .map(|a| div().text_sm().child(a).into_any_element())
        };
        said.unwrap_or_else(|| {
            div()
                .text_sm()
                .text_color(Tone::Muted.hsla(cx))
                .child(t!("没写", "Not said"))
                .into_any_element()
        })
    }

    /// Whether any option of decision `i` has something in this row.
    fn answered(&self, i: usize, options: usize, cell: Cell) -> bool {
        (0..options).any(|k| self.doc.find(What::Side(i, k, cell)).is_some())
    }

    /// Whether the code of decision `i` shows. Beside answers in words it waits for a click: in
    /// narrow columns it is the longest row and says the least. An open comment on it opens it.
    fn code_shows(&self, i: usize, d: &Decision) -> bool {
        if let Some(open) = self.code_open.get(&i) {
            return *open;
        }
        let options = d.sides().len();
        let words = ROWS[..5].iter().any(|c| self.answered(i, options, *c));
        let on_code = |at: usize| {
            let what = self.doc.what_at(at);
            matches!(what, Some(What::Side(of, _, Cell::Code)) if of == i)
        };
        !words
            || self
                .talk
                .iter()
                .any(|c| !c.settled() && c.range.as_ref().is_some_and(|r| on_code(r.start)))
    }

    /// The few lines that show what an option means, its file above them.
    fn code(&self, i: usize, k: usize, d: &Decision, cx: &mut Context<Self>) -> Option<AnyElement> {
        let at = self.doc.find(What::Side(i, k, Cell::Code))?;
        let path = d.sides().get(k)?.snippet?.path.clone();
        let view = self.piece_with(at, |v| v, cx);
        Some(
            v_flex()
                .w_full()
                .gap_1()
                .child(
                    h_flex()
                        .flex_wrap()
                        .gap_x_2()
                        .text_xs()
                        .text_color(Tone::Muted.hsla(cx))
                        .children(path.map(|p| div().min_w_0().child(p)))
                        // Written before the work starts: not the code that will land.
                        .child(t!("大概是这样", "Roughly like this")),
                )
                .child(div().w_full().min_w_0().text_sm().child(view))
                .into_any_element(),
        )
    }

    /// Opens and closes the code of every option at once: it is there to be compared.
    fn code_fold(&self, i: usize, d: &Decision, cx: &mut Context<Self>) -> Option<AnyElement> {
        let options = d.sides().len();
        if options < 2 || !self.answered(i, options, Cell::Code) {
            return None;
        }
        let open = self.code_shows(i, d);
        let label = if open {
            t!("收起代码", "Hide the code")
        } else {
            t!("看代码的区别", "Compare the code")
        };
        let id = SharedString::from(format!("plan-code-{i}"));
        let button = parts::lesser(id, label, cx).xsmall();
        Some(
            h_flex()
                .child(button.on_click(cx.listener(move |p, _, _, cx| {
                    p.code_open.insert(i, !open);
                    cx.notify();
                })))
                .into_any_element(),
        )
    }
}

/// Every option as wide as the next, whatever is in it.
fn column() -> Div {
    v_flex().flex_1().min_w_0().px_3().py_2()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn options_stand_side_by_side_as_far_as_they_fit() {
        assert_eq!(abreast(900., 1.), 4);
        assert_eq!(abreast(860., 1.), 3);
        assert_eq!(abreast(860., 1.4), 2);
        assert_eq!(abreast(460., 1.), 1);
        assert_eq!(abreast(100., 1.), 1);
        let sizes = |options, fit| -> Vec<usize> {
            tables(options, fit).into_iter().map(|t| t.len()).collect()
        };
        assert_eq!(sizes(2, 4), [2]);
        assert_eq!(sizes(3, 2), [2, 1]);
        assert_eq!(sizes(4, 3), [2, 2]);
        assert_eq!(sizes(2, 1), [1, 1]);
    }
}
