//! The report drawn: headline, where the time went (a stacked bar and its legend), then a lane per
//! run on one time axis, each stretch a block you can hover for what it was, then the hints.
//! Colours come from `ui::tone` only: one series colour per kind, idle grey, failures caution.

use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, IntoElement, RenderOnce, SharedString, TestSupportExt as _, Window, div, px,
    relative,
};

use super::fmt::dur;
use super::model::{Kind, Report};
use super::summary::{detail, headline, hints, shares};
use super::timeline::{Lane, Timeline};
use crate::ui::tone::Tone;
use crate::{t, tf};

/// Width of the captions left of the lanes.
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
}

impl ReportChart {
    #[must_use]
    pub fn new(report: Report, timeline: Timeline) -> Self {
        Self { report, timeline }
    }
}

fn muted(text: impl Into<SharedString>, cx: &App) -> impl IntoElement {
    div()
        .text_xs()
        .text_color(Tone::Muted.hsla(cx))
        .child(text.into())
}

fn share_bar(r: &Report, cx: &App) -> AnyElement {
    let Some(root) = r.root() else {
        return div().into_any_element();
    };
    let parts = shares(&root.subtree);
    #[allow(clippy::cast_precision_loss)]
    let whole = parts.iter().map(|s| s.ms).sum::<u64>().max(1) as f32;
    let bar = h_flex()
        .id("report-shares")
        .w_full()
        .h(px(10.0))
        .rounded_sm()
        .overflow_hidden()
        .bg(Tone::Surface.hsla(cx))
        .children(parts.iter().map(|s| {
            #[allow(clippy::cast_precision_loss)]
            let w = s.ms as f32 / whole;
            div()
                .h_full()
                .w(relative(w))
                .bg(kind_tone(Some(s.kind)).hsla(cx))
        }));
    let legend = h_flex().gap_3().flex_wrap().children(parts.iter().map(|s| {
        h_flex()
            .gap_1()
            .child(
                div()
                    .size(px(8.0))
                    .rounded_sm()
                    .bg(kind_tone(Some(s.kind)).hsla(cx)),
            )
            .child(muted(
                format!(
                    "{} {} {} · {}%",
                    s.kind.icon(),
                    s.kind.name(),
                    dur(s.ms),
                    s.pct
                ),
                cx,
            ))
    }));
    v_flex().gap_1().child(bar).child(legend).into_any_element()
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
                    .left(relative(at))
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
    let bars = l.bars.iter().map(|b| {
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

impl RenderOnce for ReportChart {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let r = &self.report;
        let t = &self.timeline;
        let head = r.root().map(|root| {
            v_flex()
                .gap_1()
                .child(div().text_lg().child(root.title.clone()))
                .child(muted(headline(&root.subtree).join(" · "), cx))
        });
        let rows: Vec<_> = t
            .lanes
            .iter()
            .enumerate()
            .map(|(i, l)| {
                let same = i > 0 && t.lanes[i - 1].task_id == l.task_id && l.task_id.is_some();
                lane(r, i, l, same, cx).into_any_element()
            })
            .collect();
        let hint_rows = hints(r);
        let hint_list = v_flex().gap_1().children(hint_rows.into_iter().map(|h| {
            h_flex()
                .gap_2()
                .child(
                    div()
                        .text_color(if h.warn { Tone::Caution } else { Tone::Muted }.hsla(cx))
                        .child(if h.warn { "⚠" } else { "ℹ" }),
                )
                // Long hints wrap instead of running off the page.
                .child(div().flex_1().min_w(px(0.0)).text_sm().child(h.text))
                .children(h.saving.map(|s| muted(tf!("（{s}）", "({s})"), cx)))
        }));
        v_flex()
            .id("report")
            .size_full()
            .p_4()
            .gap_4()
            .overflow_y_scroll()
            .children(head)
            .child(share_bar(r, cx))
            .child(if rows.is_empty() {
                muted(t!("还没有运行记录", "No runs yet"), cx).into_any_element()
            } else {
                v_flex()
                    .gap_1()
                    .child(axis(t, cx))
                    .children(rows)
                    .into_any_element()
            })
            .child(div().text_sm().child(if r.hints.is_empty() {
                t!(
                    "💡 没看出明显可以优化的地方",
                    "💡 Nothing obvious to optimise"
                )
            } else {
                t!("💡 可以优化的地方", "💡 Could be optimised")
            }))
            .child(hint_list)
    }
}
