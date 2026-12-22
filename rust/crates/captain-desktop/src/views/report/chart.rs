//! The report drawn as a ledger (design A, Luke 12/21): a sentence that says what happened, four
//! figures, where the working time went, what could be better, the task/run table, then a lane
//! per run on one time axis whose stretches you can hover. Colours come from `ui::tone` only: one
//! series colour per kind, idle grey, failures caution.

use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Entity, IntoElement, RenderOnce, SharedString, TestSupportExt as _, Window,
    div, px, relative,
};

use super::costs_view::heading;
use super::fmt::{dur, pct};
use super::ledger::{Figure, Open, figures, rows, split, takeaway};
use super::model::{Kind, Report};
use super::page::ReportTab;
use super::summary::{HintRow, detail, hints};
use super::timeline::{Lane, Timeline};
use crate::ui::tone::Tone;
use crate::{t, tf};
use gpui_kit::FontWeight;

/// Width of the captions left of the lanes.
/// A window this wide shows every table whole: the sidebar, the page's padding, the widest table.
const WIDE: f32 = 240.0 + 48.0 + super::table::TABLE_W;
const CAPTION_W: f32 = 220.0;

/// Widest a bar's tooltip gets; longer lines wrap.
const TIP_W: f32 = 360.0;
const LANE_H: f32 = 18.0;

/// One colour per kind, none red or green; idle is the quiet grey.
#[must_use]
pub fn kind_tone(kind: Option<Kind>) -> Tone {
    match kind {
        Some(Kind::Llm) => Tone::Series(2),
        Some(Kind::Tool) => Tone::Series(1),
        Some(Kind::Subagent) => Tone::Series(0),
        Some(Kind::WaitPerson) => Tone::Series(3),
        Some(Kind::Captain) => Tone::Series(4),
        Some(Kind::Idle) | None => Tone::Series(5),
    }
}

#[derive(Debug, IntoElement)]
pub struct ReportChart {
    report: Report,
    timeline: Timeline,
    tab: Entity<ReportTab>,
    open: Open,
    with_idle: bool,
}

impl ReportChart {
    #[must_use]
    pub fn new(
        report: Report,
        timeline: Timeline,
        tab: Entity<ReportTab>,
        open: Open,
        with_idle: bool,
    ) -> Self {
        Self {
            report,
            timeline,
            tab,
            open,
            with_idle,
        }
    }
}

fn muted(text: impl Into<SharedString>, cx: &App) -> impl IntoElement {
    div()
        .text_xs()
        .text_color(Tone::Muted.hsla(cx))
        .child(text.into())
}

/// Cut-off columns looked lost: nothing said that the tables scroll (Mac mini 12/22).
fn scroll_note(cx: &App) -> impl IntoElement {
    muted(
        t!(
            "窗口较窄：下面的表格可以左右滚动",
            "Narrow window: the tables below scroll sideways"
        ),
        cx,
    )
}

fn share_bar(r: &Report, with_idle: bool, tab: &Entity<ReportTab>, cx: &App) -> AnyElement {
    let Some(root) = r.root() else {
        return div().into_any_element();
    };
    let parts = split(&root.subtree, with_idle);
    let whole_ms = parts.iter().map(|s| s.1).sum::<u64>();
    #[allow(clippy::cast_precision_loss)]
    let whole = whole_ms.max(1) as f32;
    let bar = h_flex()
        .id("report-shares")
        .w_full()
        .h(px(12.0))
        .gap(px(2.0))
        .rounded_sm()
        .overflow_hidden()
        .children(parts.iter().map(|(k, ms)| {
            #[allow(clippy::cast_precision_loss)]
            let w = *ms as f32 / whole;
            div()
                .h_full()
                .w(relative(w))
                .bg(kind_tone(Some(*k)).hsla(cx))
        }));
    let legend = h_flex()
        .gap_4()
        .flex_wrap()
        .children(parts.iter().map(|(k, ms)| {
            h_flex()
                .gap_1()
                .items_center()
                .child(
                    div()
                        .size(px(10.0))
                        .rounded_sm()
                        .bg(kind_tone(Some(*k)).hsla(cx)),
                )
                .child(div().text_xs().child(format!("{} {}", k.icon(), k.name())))
                .child(muted(format!("{} · {}%", dur(*ms), pct(*ms, whole_ms)), cx))
        }));
    let idle = root.subtree.idle_ms;
    let tab = tab.clone();
    let toggle = Checkbox::new("report-with-idle")
        .label(tf!(
            "把空闲也算进来（{}）",
            "Count idle time too ({})",
            dur(idle)
        ))
        .checked(with_idle)
        .on_click(move |on: &bool, _, cx| {
            let on = *on;
            tab.update(cx, |t, cx| t.set_with_idle(on, cx));
        });
    v_flex()
        .gap_2()
        .child(
            h_flex()
                .justify_between()
                .items_center()
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(if with_idle {
                            t!("时间花在哪", "Where the time went")
                        } else {
                            t!("干活时间花在哪", "Where the working time went")
                        }),
                )
                .when(idle > 0, |d| d.child(toggle)),
        )
        .child(bar)
        .child(legend)
        .into_any_element()
}

fn figure(f: &Figure, cx: &App) -> impl IntoElement {
    v_flex()
        .flex_1()
        .min_w(px(0.0))
        .gap_1()
        .p_3()
        .rounded_lg()
        .bg(Tone::Surface.hsla(cx))
        .child(muted(f.label.clone(), cx))
        .child(
            div()
                .text_xl()
                .font_weight(FontWeight::SEMIBOLD)
                .child(f.value.clone()),
        )
        .child(muted(f.sub.clone(), cx))
}

fn hint_card(i: usize, h: HintRow, cx: &App) -> impl IntoElement {
    h_flex()
        .id(SharedString::from(format!("hint-{i}")))
        .test_support()
        .aria_label(SharedString::from(h.text.clone()))
        .gap_3()
        .items_start()
        .p_3()
        .rounded_lg()
        .border_1()
        .border_color(Tone::Border.hsla(cx))
        .child(
            div()
                .text_color(if h.warn { Tone::Caution } else { Tone::Muted }.hsla(cx))
                .child(if h.warn { "⚠" } else { "ℹ" }),
        )
        // Long hints wrap instead of running off the page.
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .text_sm()
                .child(crate::ui::marks::styled(&h.text, cx)),
        )
        .children(h.saving.map(|s| muted(s, cx)))
}

fn axis(t: &Timeline, cx: &App) -> impl IntoElement {
    h_flex().child(div().w(px(CAPTION_W)).flex_none()).child(
        div()
            .relative()
            .flex_1()
            .h(px(14.0))
            .children(t.ticks.iter().map(|k| {
                #[allow(clippy::cast_possible_truncation)]
                let at = k.at as f32;
                div()
                    .absolute()
                    // The last ones grow to the left, or they wrap at the edge.
                    .map(|d| {
                        if at > 0.9 {
                            d.right(relative(1. - at))
                        } else {
                            d.left(relative(at))
                        }
                    })
                    .whitespace_nowrap()
                    .child(muted(k.label.clone(), cx))
            })),
    )
}

/// `same_task`: the lane above is the same task's (a trial's variants, a rerun), so its title is
/// left out and the caption (role · model) is what tells the lanes apart.
fn lane(r: &Report, i: usize, l: &Lane, same_task: bool, cx: &App) -> impl IntoElement {
    let run = r.runs.iter().find(|x| x.run_id == l.run_id);
    let state = run.map_or("", |x| super::model::state_name(&x.state));
    #[allow(clippy::cast_precision_loss)]
    let indent = l.depth as f32 * 12.0;
    let title = if l.task_title.is_empty() {
        t!("其他运行", "Other runs").to_owned()
    } else {
        l.task_title.clone()
    };
    #[allow(clippy::cast_possible_truncation)]
    let (from, to) = (l.from as f32, l.to as f32);
    // Idle is the lane's thin line already: a block for it would drown the working stretches.
    let bars = l
        .bars
        .iter()
        .filter(|b| b.kind != Some(Kind::Idle))
        .map(|b| {
            let lines = run
                .and_then(|x| x.segments.get(b.segment))
                .map(detail)
                .unwrap_or_default();
            let label: SharedString = lines.join(" · ").into();
            let tip = lines;
            #[allow(clippy::cast_possible_truncation)]
            let (bf, bt) = (b.from as f32, b.to as f32);
            div()
                .id(SharedString::from(format!("bar-{i}-{}", b.segment)))
                .test_support()
                .aria_label(label)
                .absolute()
                .top(px(2.0))
                .h(px(LANE_H - 4.0))
                .left(relative(bf))
                // A stretch too short for the axis still shows as a sliver.
                .w(relative((bt - bf).max(0.0)))
                .min_w(px(2.0))
                .rounded_sm()
                .bg(kind_tone(b.kind).hsla(cx))
                .when(b.failed, |d| {
                    d.border_1().border_color(Tone::Caution.hsla(cx))
                })
                // One line per div and a max width: a wide tooltip that fits neither side of the bar
                // is pinned to x = 0 by GPUI, far from the bar hovered.
                .tooltip(move |window, cx| {
                    let tip = tip.clone();
                    Tooltip::element(move |_, _| {
                        v_flex()
                            .max_w(px(TIP_W))
                            .children(tip.iter().map(|l| div().child(l.clone())))
                    })
                    .build(window, cx)
                })
        });
    h_flex()
        .id(SharedString::from(format!("lane-{i}")))
        .test_support()
        .aria_label(SharedString::from(format!("{title} {} {state}", l.caption)))
        .w_full()
        .child(
            v_flex()
                .w(px(CAPTION_W))
                .flex_none()
                .pl(px(indent))
                .pr_2()
                .when(!same_task, |d| {
                    d.child(div().text_sm().truncate().child(title.clone()))
                })
                .child(muted(
                    format!(
                        "{}{}",
                        l.caption,
                        if l.live {
                            t!(" · 进行中", " · in progress")
                        } else {
                            ""
                        }
                    ),
                    cx,
                )),
        )
        .child(
            div()
                .relative()
                .flex_1()
                .h(px(LANE_H))
                .child(
                    div()
                        .absolute()
                        .top(px(LANE_H / 2.0 - 1.0))
                        .h(px(2.0))
                        .left(relative(from))
                        .w(relative((to - from).max(0.0)))
                        .bg(Tone::Border.hsla(cx)),
                )
                .children(bars),
        )
}

/// The task's title and the sentence that says what happened.
fn head(r: &Report, cx: &App) -> Option<impl IntoElement> {
    r.root().map(|root| {
        let line = takeaway(r);
        v_flex()
            .gap_2()
            .child(
                div()
                    .text_lg()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(root.title.clone()),
            )
            .when(!line.is_empty(), |d| {
                d.child(
                    div()
                        .id("report-takeaway")
                        .test_support()
                        .aria_label(SharedString::from(line.clone()))
                        .text_sm()
                        .text_color(Tone::Muted.hsla(cx))
                        .child(line),
                )
            })
    })
}

impl RenderOnce for ReportChart {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let r = &self.report;
        let t = &self.timeline;
        let head = head(r, cx);
        let figs = figures(r);
        let lanes: Vec<_> = t
            .lanes
            .iter()
            .enumerate()
            .map(|(i, l)| {
                let same = i > 0 && t.lanes[i - 1].task_id == l.task_id && l.task_id.is_some();
                lane(r, i, l, same, cx).into_any_element()
            })
            .collect();
        let hint_rows = hints(r);
        let table_rows = rows(r, &self.open);
        v_flex()
            .id("report")
            .size_full()
            .px_6()
            .py_5()
            .gap_6()
            .overflow_y_scroll()
            .children(head)
            .when(!figs.is_empty(), |d| {
                d.child(
                    h_flex()
                        .gap_3()
                        .children(figs.iter().map(|f| figure(f, cx))),
                )
            })
            .child(share_bar(r, self.with_idle, &self.tab, cx))
            .children((window.viewport_size().width < px(WIDE)).then(|| scroll_note(cx)))
            .children(super::costs_view::costs(r, &self.open, &self.tab, cx))
            .when(!hint_rows.is_empty(), |d| {
                d.child(
                    v_flex()
                        .gap_2()
                        .child(heading(t!("可以优化的地方", "Could be better")))
                        .children(
                            hint_rows
                                .into_iter()
                                .enumerate()
                                .map(|(i, h)| hint_card(i, h, cx)),
                        ),
                )
            })
            .when(!table_rows.is_empty(), |d| {
                d.child(
                    v_flex()
                        .gap_2()
                        .child(heading(t!("按任务和运行", "By task and run")))
                        .child(super::table::table(r, &table_rows, &self.tab, cx)),
                )
            })
            .child(if lanes.is_empty() {
                muted(t!("还没有运行记录", "No runs yet"), cx).into_any_element()
            } else {
                v_flex()
                    .gap_1()
                    .child(
                        h_flex()
                            .justify_between()
                            .child(heading(t!("时间线", "Timeline")))
                            .child(muted(
                                t!(
                                    "块 = 在干活 · 细线 = 等待 · 悬停看那一段",
                                    "Blocks = working · thin line = waiting · hover for detail"
                                ),
                                cx,
                            )),
                    )
                    .child(axis(t, cx))
                    .children(lanes)
                    .into_any_element()
            })
    }
}
