//! The task's detail beside its terminal, drawn from [`super::detail::Detail`]. Only the
//! status mark and the verdict take a colour; text is body or muted grey; task names are links.

use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, ClickEvent, SharedString, TestSupportExt as _, div};

use super::detail::{Detail, Evidence, TaskRef};
use crate::app::nav;
use crate::app::routes::{Route, TaskTab};
use crate::ui::tone::Tone;
use crate::{t, tf};

fn line(id: &'static str, text: String, tone: Tone, cx: &App) -> AnyElement {
    div()
        .id(id)
        .test_support()
        .aria_label(SharedString::from(text.clone()))
        .text_xs()
        .text_color(tone.hsla(cx))
        .child(text)
        .into_any_element()
}

/// `⇠ 等 [A]、[B]`: each task name opens its page (Luke 12/21).
fn task_refs(id: &'static str, head: &str, tail: &str, refs: &[TaskRef], cx: &App) -> AnyElement {
    let names: Vec<&str> = refs.iter().map(|r| r.title.as_str()).collect();
    let mut row = h_flex()
        .id(id)
        .test_support()
        .aria_label(SharedString::from(format!(
            "{head}{}{tail}",
            names.join(t!("、", ", "))
        )))
        .flex_wrap()
        .text_xs()
        .text_color(Tone::Muted.hsla(cx))
        .child(head.to_owned());
    for (i, r) in refs.iter().enumerate() {
        let to = r.id.clone();
        let sep = if i + 1 < refs.len() {
            t!("、", ", ")
        } else {
            ""
        };
        row = row.child(
            div()
                .id(SharedString::from(format!("{id}-{}", r.id)))
                .text_color(Tone::Text.hsla(cx))
                .cursor_pointer()
                .hover(gpui_kit::Styled::underline)
                .on_click(move |_: &ClickEvent, _, cx| {
                    let to = Route::Task {
                        id: to.clone(),
                        tab: TaskTab::Work,
                    };
                    nav::go(to, cx);
                })
                .test_support()
                .aria_label(SharedString::from(r.title.clone()))
                .child(r.title.clone()),
        );
        if !sep.is_empty() {
            row = row.child(sep);
        }
    }
    if !tail.is_empty() {
        row = row.child(tail.to_owned());
    }
    row.into_any_element()
}

fn section(id: &'static str, head: &str, body: &str, cx: &App) -> Option<AnyElement> {
    (!body.is_empty()).then(|| {
        v_flex()
            .gap_0p5()
            .child(
                div()
                    .text_xs()
                    .text_color(Tone::Muted.hsla(cx))
                    .child(head.to_owned()),
            )
            .child(
                div()
                    .id(id)
                    .test_support()
                    .aria_label(SharedString::from(body.to_owned()))
                    .text_sm()
                    .text_color(Tone::Text.hsla(cx))
                    .whitespace_normal()
                    .child(body.to_owned()),
            )
            .into_any_element()
    })
}

/// The detail block; `id`s are `detail-*` for the driver.
#[must_use]
pub fn detail_view(x: &Detail, cx: &App) -> AnyElement {
    let mut rows: Vec<AnyElement> = vec![
        h_flex()
            .gap_1()
            .child(
                div()
                    .text_color(x.status.tone().hsla(cx))
                    .child(x.status.shape()),
            )
            .child(
                div()
                    .id("detail-title")
                    .test_support()
                    .aria_label(SharedString::from(format!(
                        "{} {}",
                        x.title,
                        x.status.label()
                    )))
                    .text_sm()
                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                    .whitespace_normal()
                    .child(x.title.clone()),
            )
            .into_any_element(),
    ];
    if !x.meta.is_empty() {
        rows.push(line("detail-meta", x.meta.clone(), Tone::Muted, cx));
    }
    if !x.waits.is_empty() {
        let head = t!("⇠ 等 ", "⇠ waits for ");
        rows.push(task_refs("detail-waits", head, "", &x.waits, cx));
    }
    if !x.holds.is_empty() {
        let tail = t!(" 在等它", " wait for it");
        rows.push(task_refs("detail-holds", "⇢ ", tail, &x.holds, cx));
    }
    if let Some((kind, text)) = &x.evidence {
        // A failed check is shown, not asked: its Needs-you card is the red one.
        let tone = match kind {
            Evidence::Pass => Tone::Success,
            Evidence::Bad => Tone::Caution,
            Evidence::Checking => Tone::Muted,
        };
        // Say who judged: "Evidence PASS" read as if it came from nowhere (Luke 12/21).
        let by = x
            .judged_by
            .as_deref()
            .map_or_else(String::new, |b| tf!("（{b} 判定）", " (by {b})"));
        let text = if *kind == Evidence::Checking {
            text.clone()
        } else {
            tf!("验收 {text}{by}", "Verified {text}{by}")
        };
        rows.push(line("detail-evidence", text, tone, cx));
    }
    if let Some(r) = &x.run {
        rows.push(line("detail-run", r.clone(), Tone::Muted, cx));
    }
    if let Some(c) = &x.cost {
        rows.push(line("detail-cost", c.clone(), Tone::Muted, cx));
    }
    if x.options > 0 {
        let t = tf!(
            "{} 个拆法待选：在计划页选一个",
            "{} splits to choose from: pick one on the plan page",
            x.options
        );
        rows.push(line("detail-options", t, Tone::Text, cx));
    }
    rows.extend(section(
        "detail-brief",
        t!("任务说明", "Brief"),
        &x.brief,
        cx,
    ));
    rows.extend(section(
        "detail-acceptance",
        t!("完成条件", "Done when"),
        &x.acceptance,
        cx,
    ));
    v_flex()
        .id("task-detail")
        .gap_1()
        .p_2()
        .children(rows)
        .into_any_element()
}
