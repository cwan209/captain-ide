//! The report's 钱花在哪 section (Luke 12/21): the money bar, cost by role, the context sessions
//! carried and never used, and each session's opening prompt in parts. Data from `costs`.

use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Entity, FontWeight, IntoElement, SharedString, TestSupportExt as _, div, px,
    relative,
};

use super::costs::{
    RoleRow, Slice, Unused, breakdown, part_kind, part_name, pct, roles, run_contexts, unused,
    unused_total,
};
use super::fmt::{count, money, small_money};
use super::ledger::Open;
use super::model::Report;
use super::page::ReportTab;
use crate::ui::tone::Tone;
use crate::{t, tf};

const NAME_W: f32 = 220.0;
const NUM_W: f32 = 110.0;
/// The tables' columns and the gaps between them.
const ROLES_W: f32 = NAME_W + 4.0 * NUM_W + 48.0;
const UNUSED_W: f32 = 2.0 * NAME_W + 3.0 * NUM_W + 48.0;

fn muted(text: impl Into<SharedString>, cx: &App) -> gpui_kit::Div {
    div()
        .text_xs()
        .text_color(Tone::Muted.hsla(cx))
        .child(text.into())
}

fn cell(w: f32, text: impl Into<SharedString>) -> gpui_kit::Div {
    div().w(px(w)).flex_none().text_sm().child(text.into())
}

/// A table of fixed columns: a narrow window scrolls it instead of cutting the last ones off.
fn sideways(id: &'static str, width: f32, table: AnyElement) -> AnyElement {
    div()
        .id(id)
        .w_full()
        .overflow_x_scroll()
        .child(div().min_w(px(width)).child(table))
        .into_any_element()
}

fn series(i: usize) -> Tone {
    Tone::Series(u8::try_from(i % 6).unwrap_or(0))
}

#[must_use]
pub fn heading(text: &'static str) -> gpui_kit::Div {
    div()
        .text_sm()
        .font_weight(FontWeight::SEMIBOLD)
        .child(text)
}

fn money_bar(slices: &[Slice], cx: &App) -> AnyElement {
    let bar = h_flex()
        .id("report-money")
        .w_full()
        .h(px(12.0))
        .gap(px(2.0))
        .rounded_sm()
        .overflow_hidden()
        .children(slices.iter().enumerate().map(|(i, s)| {
            #[allow(clippy::cast_possible_truncation)]
            div()
                .h_full()
                .w(relative(s.frac as f32))
                .bg(series(i).hsla(cx))
        }));
    let legend = v_flex()
        .gap_1()
        .children(slices.iter().enumerate().map(|(i, s)| {
            let line = format!("{} {} · {}", s.label, small_money(s.usd), pct(s.frac));
            h_flex()
                .id(SharedString::from(format!("report-money-{i}")))
                .test_support()
                .aria_label(SharedString::from(line.clone()))
                .gap_2()
                // The note goes under its line when the window has no room beside it.
                .flex_wrap()
                .items_center()
                .child(div().size(px(10.0)).rounded_sm().bg(series(i).hsla(cx)))
                .child(div().text_sm().child(line))
                .child(muted(s.note.clone(), cx).max_w_full())
        }));
    v_flex().gap_2().child(bar).child(legend).into_any_element()
}

fn role_table(rows: &[RoleRow], cx: &App) -> AnyElement {
    let head = h_flex()
        .gap_3()
        .text_color(Tone::Muted.hsla(cx))
        .child(cell(NAME_W, t!("角色", "Role")).text_xs())
        .child(cell(NUM_W, t!("会话", "Sessions")).text_xs())
        .child(cell(NUM_W, t!("花费", "Cost")).text_xs())
        .child(cell(NUM_W, t!("其中启动", "Starting")).text_xs())
        .child(cell(NUM_W, t!("其中缓存重写", "Rewrites")).text_xs());
    v_flex()
        .gap_1()
        .child(head)
        .children(rows.iter().map(|r| {
            h_flex()
                .gap_3()
                .child(cell(NAME_W, r.label.clone()))
                .child(cell(NUM_W, r.runs.to_string()))
                .child(cell(
                    NUM_W,
                    format!("{} · {}", money(r.usd, r.estimate), pct(r.frac)),
                ))
                .child(cell(NUM_W, small_money(r.startup)))
                .child(cell(NUM_W, small_money(r.rewarm)))
        }))
        .into_any_element()
}

fn unused_row(u: &Unused, label: String, cx: &App) -> gpui_kit::Stateful<gpui_kit::Div> {
    h_flex()
        .id(SharedString::from(format!("unused:{}", u.name)))
        .gap_3()
        .child(cell(NAME_W, label).truncate())
        .child(cell(NAME_W, u.what.clone()).text_color(Tone::Muted.hsla(cx)))
        .child(cell(
            NUM_W,
            tf!("{}/{} 个会话", "{}/{} sessions", u.sessions, u.of),
        ))
        .child(cell(NUM_W, count(u.tokens)))
        .child(cell(NUM_W, small_money(u.usd)))
}

fn unused_table(rows: &[Unused], open: &Open, tab: &Entity<ReportTab>, cx: &App) -> AnyElement {
    let head = h_flex()
        .gap_3()
        .text_color(Tone::Muted.hsla(cx))
        .child(cell(NAME_W, t!("内容", "Part")).text_xs())
        .child(cell(NAME_W, t!("情况", "Why")).text_xs())
        .child(cell(NUM_W, t!("没用到的会话", "Sessions unused")).text_xs())
        .child(cell(NUM_W, t!("tokens 合计", "Tokens, summed")).text_xs())
        .child(cell(NUM_W, t!("花费合计", "Cost, summed")).text_xs());
    v_flex()
        .gap_1()
        .child(head)
        .children(rows.iter().map(|u| {
            if u.tools.is_empty() {
                return unused_row(u, u.name.clone(), cx).into_any_element();
            }
            let key = format!("unused:{}", u.name);
            let is_open = open.is_open(&key, false);
            let (tab, k) = (tab.clone(), key.clone());
            let mark = if is_open { "▾" } else { "▸" };
            let row = unused_row(u, format!("{mark} {}", u.name), cx)
                .test_support()
                .aria_label(SharedString::from(format!(
                    "{mark} {} · {}",
                    u.name, u.what
                )))
                .cursor_pointer()
                .hover(|s| s.bg(Tone::Selected.hsla(cx)))
                .on_click(move |_, _, cx| tab.update(cx, |t, cx| t.toggle(&k, false, cx)));
            v_flex()
                .child(row)
                .when(is_open, |d| {
                    d.child(
                        v_flex()
                            .pl_6()
                            .gap_1()
                            .children(u.tools.iter().map(|t| unused_row(t, t.name.clone(), cx))),
                    )
                })
                .into_any_element()
        }))
        .into_any_element()
}

fn run_parts(r: &Report, run_id: &str, cx: &App) -> AnyElement {
    let Some(c) = r
        .runs
        .iter()
        .find(|x| x.run_id == run_id)
        .and_then(|x| x.context.as_ref())
    else {
        return div().into_any_element();
    };
    v_flex()
        .pl_6()
        .gap_1()
        .children(c.parts.iter().map(|p| {
            let mark = match p.used {
                Some(true) => t!("用到了", "used"),
                Some(false) => t!("没用到", "not used"),
                None => "",
            };
            h_flex()
                .gap_3()
                .child(cell(NAME_W, part_name(&p.name).to_owned()).truncate())
                .child(cell(NUM_W, part_kind(&p.kind)).text_color(Tone::Muted.hsla(cx)))
                .child(cell(NUM_W, format!("{} tokens", count(p.tokens))))
                .child(cell(
                    NAME_W,
                    tf!(
                        "启动 {} · 重读 {}",
                        "start {} · again {}",
                        small_money(p.start_usd.unwrap_or(0.0)),
                        small_money(p.carry_usd.unwrap_or(0.0))
                    ),
                ))
                .child(cell(NUM_W, mark).when(p.used == Some(false), |d| {
                    d.text_color(Tone::Caution.hsla(cx))
                }))
        }))
        .into_any_element()
}

fn sessions(r: &Report, open: &Open, tab: &Entity<ReportTab>, cx: &App) -> AnyElement {
    v_flex()
        .gap_1()
        .children(run_contexts(r).into_iter().map(|c| {
            let key = format!("ctx:{}", c.run_id);
            let is_open = open.is_open(&key, false);
            let tab = tab.clone();
            let k = key.clone();
            let line = tf!(
                "{} {} · {} tokens · {} · 启动 {} · 没用到 {}",
                "{} {} · {} tokens · {} · start {} · unused {}",
                if is_open { "▾" } else { "▸" },
                c.caption,
                count(c.tokens),
                if c.warm {
                    t!("热启动", "warm")
                } else {
                    t!("冷启动", "cold")
                },
                small_money(c.start),
                small_money(c.unused)
            );
            v_flex()
                .child(
                    div()
                        .id(SharedString::from(key))
                        .test_support()
                        .aria_label(SharedString::from(line.clone()))
                        .text_sm()
                        .cursor_pointer()
                        .hover(|s| s.bg(Tone::Selected.hsla(cx)))
                        .on_click(move |_, _, cx| tab.update(cx, |t, cx| t.toggle(&k, false, cx)))
                        .child(line),
                )
                .when(is_open, |d| d.child(run_parts(r, &c.run_id, cx)))
        }))
        .into_any_element()
}

/// The section, or nothing when the daemon gave no cost detail (older than 1.34.0).
#[must_use]
pub fn costs(r: &Report, open: &Open, tab: &Entity<ReportTab>, cx: &App) -> Option<AnyElement> {
    let slices = breakdown(r);
    if slices.is_empty() {
        return None;
    }
    let roles = roles(r);
    let waste = unused(r);
    let mut col = v_flex()
        .id("report-costs")
        .gap_3()
        .child(heading(t!("钱花在哪", "Where the money went")))
        .child(money_bar(&slices, cx));
    if !roles.is_empty() {
        col = col.child(sideways("report-roles", ROLES_W, role_table(&roles, cx)));
    }
    if let Some((usd, share)) = unused_total(r) {
        col = col
            .child(heading(t!("启动时带上、后来没用到的内容", "Loaded at the start, never used")))
            .child(muted(
                tf!(
                    "{}（占总花费 {}）。没调用过的工具、一个 skill 都没用到的 skills 列表：每个会话启动时读一遍，之后每次请求再从缓存读一遍。各部分的 tokens 按文字长度估算，金额是从实际花费按价格比例分出来的，都是近似值。",
                    "{} ({} of the cost). Tools never called and skill lists with no skill used: read when each session starts, then again from the cache on every request. Part tokens are estimated from text length and their cost is shared out of the real cost by price; both are approximate.",
                    small_money(usd),
                    pct(share)
                ),
                cx,
            ))
            .child(sideways(
                "report-unused",
                UNUSED_W,
                unused_table(&waste, open, tab, cx),
            ));
    }
    if !run_contexts(r).is_empty() {
        col = col
            .child(heading(t!(
                "每个会话的启动上下文",
                "Each session's opening prompt"
            )))
            .child(sessions(r, open, tab, cx));
    }
    Some(col.into_any_element())
}
