//! The ledger's table: a row per task and, under an unfolded task, its runs; an unfolded run lists
//! its slowest steps. Each row shows working time split by kind, cost with its share of the whole,
//! tokens and tool calls. Failed steps are caution, never the needs-you red.

use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Entity, IntoElement, SharedString, TestSupportExt as _, div, px, relative,
};

use super::fmt::dur;
use super::ledger::{Row, Step, slowest, steps_caption};
use super::list_view::kind_tone;
use super::model::Report;
use super::page::ReportTab;
use crate::ui::tone::Tone;
use crate::{t, tf};

const CAPTION_W: f32 = 110.0;
const WORK_W: f32 = 230.0;
const BAR_W: f32 = 150.0;
const COST_W: f32 = 130.0;
const TOKENS_W: f32 = 110.0;
const TOOLS_W: f32 = 120.0;
/// The columns above, their gaps, and 180 for the task's name.
pub(super) const TABLE_W: f32 = 960.0;
const STEPS: usize = 5;

fn cell(w: f32) -> gpui_kit::Div {
    div().w(px(w)).flex_none().text_sm()
}

fn head(cx: &App) -> impl IntoElement {
    let m = |w: f32, text: &'static str| cell(w).text_xs().child(text);
    h_flex()
        .px_3()
        .py_2()
        .gap_3()
        .bg(Tone::Surface.hsla(cx))
        .text_color(Tone::Muted.hsla(cx))
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .text_xs()
                .child(t!("任务 / 运行", "Task / run")),
        )
        .child(m(CAPTION_W, t!("运行 · 模型", "Runs · model")))
        .child(m(WORK_W, t!("干活时间", "Working time")))
        .child(m(COST_W, t!("花费", "Cost")))
        .child(m(TOKENS_W, t!("Tokens 读→写", "Tokens read→written")))
        .child(m(TOOLS_W, t!("工具调用", "Tool calls")))
}

fn work_bar(row: &Row, cx: &App) -> impl IntoElement {
    let whole = row.split.iter().map(|x| x.1).sum::<u64>().max(1);
    #[allow(clippy::cast_possible_truncation, clippy::cast_precision_loss)]
    let len = BAR_W * (row.active_frac as f32).max(0.02);
    h_flex()
        .gap_2()
        .items_center()
        .child(
            h_flex()
                .w(px(len))
                .h(px(8.0))
                .rounded_sm()
                .overflow_hidden()
                .children(row.split.iter().map(|(k, ms)| {
                    #[allow(clippy::cast_precision_loss)]
                    let w = *ms as f32 / whole as f32;
                    div()
                        .h_full()
                        .w(relative(w))
                        .bg(kind_tone(Some(*k)).hsla(cx))
                })),
        )
        .child(
            div()
                .text_xs()
                .text_color(Tone::Muted.hsla(cx))
                .child(dur(row.active_ms)),
        )
}

fn cost(row: &Row, cx: &App) -> impl IntoElement {
    #[allow(clippy::cast_possible_truncation)]
    let share = row.cost_frac as f32;
    h_flex()
        .gap_2()
        .items_center()
        .child(div().w(px(56.0)).child(row.cost.clone()))
        .child(
            div()
                .w(px(60.0))
                .h(px(6.0))
                .rounded_sm()
                .bg(Tone::Surface.hsla(cx))
                .child(
                    div()
                        .h_full()
                        .w(relative(share))
                        .rounded_sm()
                        .bg(Tone::Muted.hsla(cx)),
                ),
        )
}

fn row_el(row: &Row, tab: &Entity<ReportTab>, cx: &App) -> impl IntoElement {
    let caret = match (row.expandable, row.open) {
        (false, _) => "  ",
        (true, true) => "▾ ",
        (true, false) => "▸ ",
    };
    #[allow(clippy::cast_precision_loss)]
    let indent = row.depth as f32 * 16.0;
    let key = row.key.clone();
    let default_open = row.depth == 0 && !row.run;
    let tab = tab.clone();
    let label = format!(
        "{} {} {} {} {}",
        row.title,
        row.caption,
        dur(row.active_ms),
        row.cost,
        if row.failed > 0 {
            tf!("{} 失败", "{} failed", row.failed)
        } else {
            String::new()
        }
    );
    h_flex()
        .id(SharedString::from(format!("row-{}", row.key)))
        .test_support()
        .aria_label(SharedString::from(label.trim_end().to_owned()))
        .px_3()
        .h(px(36.0))
        .gap_3()
        .items_center()
        .border_t_1()
        .border_color(Tone::Border.hsla(cx))
        .when(row.run && row.open, |d| d.bg(Tone::Selected.hsla(cx)))
        .when(row.expandable, |d| {
            d.cursor_pointer()
                .hover(|s| s.bg(Tone::Selected.hsla(cx)))
                .on_click(move |_, _, cx| {
                    tab.update(cx, |t, cx| t.toggle(&key, default_open, cx));
                })
        })
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .pl(px(indent))
                .truncate()
                .text_sm()
                .when(row.depth == 0 && !row.run, |d| {
                    d.font_weight(gpui_kit::FontWeight::SEMIBOLD)
                })
                .when(row.run, |d| d.text_color(Tone::Muted.hsla(cx)))
                .child(format!("{caret}{}", row.title)),
        )
        .child(
            cell(CAPTION_W)
                .text_color(Tone::Muted.hsla(cx))
                .truncate()
                .child(row.caption.clone()),
        )
        .child(cell(WORK_W).child(work_bar(row, cx)))
        .child(cell(COST_W).child(cost(row, cx)))
        .child(
            cell(TOKENS_W)
                .text_xs()
                .text_color(Tone::Muted.hsla(cx))
                .child(row.tokens.clone()),
        )
        .child(
            h_flex()
                .w(px(TOOLS_W))
                .flex_none()
                .text_xs()
                .whitespace_nowrap()
                .child(row.tool_calls.to_string())
                .when(row.failed > 0, |d| {
                    d.child(div().text_color(Tone::Caution.hsla(cx)).child(tf!(
                        " · {} 失败",
                        " · {} failed",
                        row.failed
                    )))
                }),
        )
}

fn step_el(s: &Step, cx: &App) -> impl IntoElement {
    h_flex()
        .gap_3()
        .h(px(26.0))
        .items_center()
        .text_xs()
        .child(
            div()
                .size(px(8.0))
                .rounded_sm()
                .bg(kind_tone(s.kind).hsla(cx)),
        )
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .truncate()
                .when(s.code, |d| d.font_family(crate::ui::mono(cx)))
                .when(s.failed, |d| d.text_color(Tone::Caution.hsla(cx)))
                .child(if s.failed {
                    tf!("{} ✗", "{} ✗", s.label)
                } else {
                    s.label.clone()
                }),
        )
        .child(
            div()
                .w(px(60.0))
                .text_color(Tone::Muted.hsla(cx))
                .child(dur(s.ms)),
        )
        .child(
            div()
                .w(px(60.0))
                .text_color(Tone::Muted.hsla(cx))
                .child(s.cost.clone()),
        )
}

fn steps(r: &Report, row: &Row, cx: &App) -> Option<AnyElement> {
    let id = row.key.strip_prefix("r:")?;
    let run = r.runs.iter().find(|x| x.run_id == id)?;
    let list = slowest(run, STEPS);
    #[allow(clippy::cast_precision_loss)]
    let indent = row.depth as f32 * 16.0 + 28.0;
    Some(
        v_flex()
            .id(SharedString::from(format!("steps-{id}")))
            .test_support()
            .pl(px(indent))
            .pr_3()
            .pb_2()
            .bg(Tone::Selected.hsla(cx))
            .child(
                div()
                    .py_1()
                    .text_xs()
                    .text_color(Tone::Muted.hsla(cx))
                    .child(steps_caption(run, list.len())),
            )
            .children(list.iter().map(|s| step_el(s, cx)))
            .into_any_element(),
    )
}

/// The whole table for `rows`, which [`super::ledger::rows`] built from the tab's fold state.
pub fn table(r: &Report, rows: &[Row], tab: &Entity<ReportTab>, cx: &App) -> AnyElement {
    v_flex()
        .id("report-table")
        .rounded_lg()
        .border_1()
        .border_color(Tone::Border.hsla(cx))
        // The columns are fixed: a narrow window scrolls them instead of cutting the last ones off.
        .overflow_x_scroll()
        .child(
            v_flex()
                .min_w(px(TABLE_W))
                .child(head(cx))
                .children(rows.iter().flat_map(|row| {
                    let mut out = vec![row_el(row, tab, cx).into_any_element()];
                    if row.run && row.open {
                        out.extend(steps(r, row, cx));
                    }
                    out
                })),
        )
        .into_any_element()
}
