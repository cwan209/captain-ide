//! The report's list on screen: a row per run with its bars, the bar over the list, and what an
//! unfolded row says. A row's bars are painted in one go instead of being an element each: a long
//! report has thousands, and they all move when the view changes.

use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, BorderStyle, Bounds, Entity, FontWeight, Hsla, IntoElement, MouseMoveEvent,
    Pixels, SharedString, TestSupportExt as _, Window, canvas, div, point, px, quad, relative,
    rems, size,
};

use super::costs::Part;
use super::fmt::{count, dur};
use super::ledger::{Step, cost_cell, run_model, slowest, steps_caption};
use super::list::{Bar, Item, List, Mode, View, What, legend, part_of};
use super::model::{Kind, Report, Run, role_name, state_name};
use super::page::ReportTab;
use crate::ui::motion;
use crate::ui::tone::Tone;
use crate::views::status_mark::StatusMark;
use crate::{t, tf};

const BAR_H: f32 = 18.0;
const THIN_H: f32 = 2.0;
/// In rems, so that it grows with the text.
const VALUE_W: f32 = 5.25;
const STEPS: usize = 5;

/// The view the bars come from, the one they go to, and how far they are.
#[derive(Debug, Clone, Copy)]
pub struct Slide {
    pub from: Mode,
    pub to: Mode,
    pub t: f32,
}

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

#[must_use]
pub fn tone(what: What) -> Tone {
    match what {
        What::Life => Tone::Border,
        What::Stretch(kind, _) => kind_tone(kind),
        What::Sum(kind, _) => kind_tone(Some(kind)),
        What::Money(part, _) => match part {
            Part::Startup => Tone::Series(0),
            Part::Rewarm => Tone::Series(1),
            Part::PlanCheck => Tone::Series(2),
            Part::Reread => Tone::Series(3),
            Part::Work => Tone::Series(4),
        },
    }
}

/// Whose bars to paint: the total's, or a row's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Whose {
    Total,
    Row(usize),
}

fn bars(l: &List, whose: Whose) -> &[Bar] {
    match whose {
        Whose::Total => &l.total,
        Whose::Row(i) => l.items.get(i).map_or(&[], |x| x.bars.as_slice()),
    }
}

/// Paints the bars over the whole of its box, whose bounds it leaves in `area`.
pub fn strip(
    list: Rc<List>,
    whose: Whose,
    slide: Slide,
    height: f32,
    area: Rc<Cell<Bounds<Pixels>>>,
    cx: &App,
) -> impl IntoElement + use<> {
    let colours: Vec<Hsla> = bars(&list, whose)
        .iter()
        .map(|b| tone(b.what).hsla(cx))
        .collect();
    let failed = Tone::Caution.hsla(cx);
    canvas(
        move |bounds, _, _| area.set(bounds),
        move |bounds, (), window, _| {
            // Long lists: only what is on screen costs anything.
            if !window.content_mask().bounds.intersects(&bounds) {
                return;
            }
            for (b, colour) in bars(&list, whose).iter().zip(&colours) {
                let p = b
                    .place(slide.from)
                    .towards(b.place(slide.to), f64::from(slide.t));
                if p.alpha < 0.01 {
                    continue;
                }
                #[allow(clippy::cast_possible_truncation)]
                let (left, wide, alpha, tall) =
                    (p.left as f32, p.width as f32, p.alpha as f32, p.tall as f32);
                let h = THIN_H + (height - THIN_H) * tall;
                // A stretch too short for the row still shows as a sliver.
                let w = (bounds.size.width * wide - px(1.0)).max(px(2.0 * alpha));
                let at = Bounds::new(
                    bounds.origin
                        + point(bounds.size.width * left, (bounds.size.height - px(h)) / 2.0),
                    size(w, px(h)),
                );
                let edge = if b.failed {
                    px(2.0).min(w / 2.0)
                } else {
                    px(0.0)
                };
                window.paint_quad(quad(
                    at,
                    px(3.0).min(w / 2.0),
                    colour.opacity(alpha),
                    edge,
                    failed.opacity(alpha),
                    BorderStyle::Solid,
                ));
            }
        },
    )
    .size_full()
}

fn muted(text: impl Into<SharedString>, cx: &App) -> gpui_kit::Div {
    div()
        .text_xs()
        .text_color(Tone::Muted.hsla(cx))
        .child(text.into())
}

/// `执行 · sonnet · 已结束 · 读 1.2M 写 35.6k tokens · 调用工具 12 次，1 次失败`.
fn facts(run: &Run) -> String {
    let t = &run.totals;
    let mut out = vec![role_name(&run.role).to_owned()];
    out.extend([run_model(run), state_name(&run.state)].map(str::to_owned));
    if t.tokens.read() + t.tokens.output > 0 {
        out.push(tf!(
            "读 {} 写 {} tokens",
            "{} tokens read, {} written",
            count(t.tokens.read()),
            count(t.tokens.output)
        ));
    }
    let failed = run.segments.iter().filter(|s| s.ok == Some(false)).count();
    if t.tool_calls > 0 {
        out.push(tf!("调用工具 {} 次", "{} tool calls", t.tool_calls));
    }
    if failed > 0 {
        out.push(tf!("{failed} 步失败", "{failed} failed"));
    }
    out.retain(|s| !s.is_empty());
    out.join(" · ")
}

/// The name column: as wide as fits, never narrower than a few words.
fn name_col() -> gpui_kit::Div {
    h_flex()
        .w(relative(0.28))
        .min_w(rems(8.75))
        .max_w(rems(16.25))
        .flex_none()
}

fn step(i: usize, s: &Step, longest: u64, cx: &App) -> impl IntoElement {
    #[allow(clippy::cast_precision_loss)]
    let len = s.ms as f32 / longest.max(1) as f32;
    h_flex()
        .gap_4()
        .items_center()
        .text_xs()
        .child(
            name_col().child(
                div()
                    .id(("step", i))
                    .min_w_0()
                    .truncate()
                    .when(s.code, |d| d.font_family(crate::ui::mono(cx)))
                    .tooltip(crate::ui::parts::whole(s.label.clone()))
                    .child(s.label.clone()),
            ),
        )
        .child(
            div().flex_1().min_w_0().child(
                div()
                    .h(px(6.0))
                    .w(relative(len))
                    .min_w(px(2.0))
                    .rounded_sm()
                    .bg(kind_tone(s.kind).hsla(cx)),
            ),
        )
        .when(s.failed, |d| {
            d.child(
                div()
                    .text_color(Tone::Caution.hsla(cx))
                    .child(t!("失败", "failed")),
            )
        })
        .child(
            muted(format!("{} · {}", dur(s.ms), s.cost), cx)
                .w(rems(VALUE_W + 1.25))
                .text_right(),
        )
}

fn unfolded(run: &Run, cx: &App) -> AnyElement {
    let list = slowest(run, STEPS);
    let longest = list.first().map_or(1, |s| s.ms);
    v_flex()
        .id(SharedString::from(format!("steps-{}", run.run_id)))
        .test_support()
        .w_full()
        .gap_2()
        .pt_1()
        .pb_4()
        .pl_8()
        .pr_3()
        .child(muted(facts(run), cx))
        .when(!list.is_empty(), |d| {
            d.child(muted(steps_caption(run, list.len()), cx))
        })
        .children(
            list.iter()
                .enumerate()
                .map(|(i, s)| step(i, s, longest, cx)),
        )
        .into_any_element()
}

/// What a row shows besides its bars.
#[derive(Debug)]
pub struct RowState<'a> {
    pub open: bool,
    /// Another row is pointed at.
    pub dim: bool,
    pub mark: Option<StatusMark>,
    /// Which version of an eval the run is.
    pub variant: Option<u32>,
    pub report: &'a Rc<Report>,
    pub list: &'a Rc<List>,
    pub slide: Slide,
}

fn value(item: &Item, run: Option<&Run>, r: &Report, m: Mode) -> String {
    match (m.view, run) {
        (View::Cost, Some(x)) => cost_cell(&x.totals),
        (View::Cost, None) => r.planning.as_ref().map_or_else(String::new, cost_cell),
        _ => dur(item.ms(m)),
    }
}

/// The row's task and what this run did for it.
fn name(
    i: usize,
    item: &Item,
    title: String,
    role: String,
    mark: Option<StatusMark>,
    cx: &App,
) -> impl IntoElement + use<> {
    #[allow(clippy::cast_precision_loss)]
    let indent = item.depth.min(4) as f32 * 14.0;
    name_col()
        .gap_2()
        .pl(px(indent))
        .child(div().w(rems(0.875)).flex_none().children(mark))
        .child(
            div()
                .id(SharedString::from(format!("name-{i}")))
                .min_w_0()
                .truncate()
                .text_sm()
                .tooltip(crate::ui::parts::whole(title.clone()))
                .child(title),
        )
        .child(muted(role, cx).flex_none())
}

pub fn row(
    i: usize,
    s: RowState<'_>,
    tab: &Entity<ReportTab>,
    window: &mut Window,
    cx: &mut App,
) -> Option<gpui_kit::Stateful<gpui_kit::Div>> {
    let item = s.list.items.get(i)?;
    let run = item.run.and_then(|n| s.report.runs.get(n));
    let key = run.map_or_else(|| "plan-checks".to_owned(), |x| x.run_id.clone());
    let title = if run.is_none() {
        t!("计划检查", "Plan checks").to_owned()
    } else if item.title.is_empty() {
        t!("其他运行", "Other runs").to_owned()
    } else {
        item.title.clone()
    };
    let role = run.map_or_else(String::new, |x| part_of(x, s.variant));
    let val = value(item, run, s.report, s.slide.to);
    let area = Rc::new(Cell::new(Bounds::default()));
    let bars = strip(
        Rc::clone(s.list),
        Whose::Row(i),
        s.slide,
        BAR_H,
        Rc::clone(&area),
        cx,
    );
    let bars = if run.is_none() && s.slide.to.view == View::Line {
        muted(
            t!(
                "开工前检查计划，没有记下时间点",
                "Before the work; its times were not kept"
            ),
            cx,
        )
        .truncate()
        .into_any_element()
    } else {
        bars.into_any_element()
    };
    let (over, moved, clicked) = (tab.clone(), tab.clone(), tab.clone());
    let head = h_flex()
        .id(SharedString::from(format!("row-{key}")))
        .test_support()
        .aria_label(SharedString::from(format!("{title} {role} {val}")))
        .gap_4()
        .px_3()
        .py_2()
        .items_center()
        .when(run.is_some(), |d| {
            d.aria_expanded(s.open)
                .cursor_pointer()
                .hover(|x| x.bg(Tone::Selected.hsla(cx)))
                .on_click(move |_, _, cx| clicked.update(cx, |t, cx| t.toggle(&key, cx)))
        })
        .child(name(i, item, title, role, s.mark, cx))
        .child(
            div()
                .id(SharedString::from(format!("bars-{i}")))
                .test_support()
                .flex_1()
                .min_w_0()
                .h(px(BAR_H))
                .on_mouse_move(move |ev: &MouseMoveEvent, _, cx| {
                    let b = area.get();
                    let x = f64::from((ev.position.x - b.origin.x) / b.size.width.max(px(1.0)));
                    let wide = f64::from(f32::from(b.size.width));
                    moved.update(cx, |t, cx| t.point_at(i, x, wide, cx));
                })
                .child(bars),
        )
        .child(
            div()
                .w(rems(VALUE_W))
                .flex_none()
                .text_right()
                .text_sm()
                .child(val),
        );
    let report = Rc::clone(s.report);
    let fold = run.map(|x| {
        let n = item.run.unwrap_or(0);
        motion::fold(
            SharedString::from(format!("fold-{}", x.run_id)),
            s.open,
            window,
            cx,
            move |_, cx| {
                report
                    .runs
                    .get(n)
                    .map_or_else(|| div().into_any_element(), |x| unfolded(x, cx))
            },
        )
    });
    Some(
        v_flex()
            .id(SharedString::from(format!("run-{i}")))
            .border_t_1()
            .border_color(Tone::Border.hsla(cx))
            .when(s.dim, |d| d.opacity(0.5))
            .on_hover(move |on, _, cx| over.update(cx, |t, cx| t.hover(i, *on, cx)))
            .child(head)
            .children(fold),
    )
}

/// The bar over the list with what its colours mean.
pub fn total(
    list: &Rc<List>,
    slide: Slide,
    title: &'static str,
    toggle: Option<AnyElement>,
    cx: &App,
) -> impl IntoElement {
    let area = Rc::new(Cell::new(Bounds::default()));
    let bar = strip(Rc::clone(list), Whose::Total, slide, 22.0, area, cx);
    let legend = legend(list, slide.to);
    let label = legend
        .iter()
        .map(|(_, name, v)| format!("{name} {v}"))
        .collect::<Vec<_>>()
        .join("，"); // lang: as-is (read aloud, never shown)
    v_flex()
        .id("report-total")
        .test_support()
        .aria_label(SharedString::from(label))
        .gap_2()
        .child(
            h_flex()
                .justify_between()
                .min_h(rems(1.75))
                .child(heading(title))
                .children(toggle),
        )
        .child(div().h(px(22.0)).w_full().child(bar))
        .child(
            h_flex()
                .flex_wrap()
                .gap_x_5()
                .gap_y_1()
                .text_xs()
                .children(legend.into_iter().map(|(what, name, v)| {
                    h_flex()
                        .gap_2()
                        .child(
                            div()
                                .size(rems(0.6875))
                                .rounded_sm()
                                .bg(tone(what).hsla(cx)),
                        )
                        .child(name)
                        .child(muted(v, cx))
                })),
        )
}

#[must_use]
pub fn heading(text: &'static str) -> gpui_kit::Div {
    div()
        .text_base()
        .font_weight(FontWeight::SEMIBOLD)
        .child(text)
}
