//! The task's detail beside its terminal, drawn from [`super::detail::Detail`]. Only the status
//! mark and the verdict take a colour; text is body or muted grey.
//!
//! Luke 12/21: the verdict line says who gave it; tasks named here (waits / waited on) open their
//! page on a click; a long brief or done-when folds to a few lines with 展开. The page scrolls this
//! panel; it only lays it out.

use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, ClickEvent, Context, ElementId, SharedString, TestSupportExt as _, Window, div,
};

use super::detail::{Detail, Evidence, TaskRef, folded, is_long};
use crate::app::nav;
use crate::app::routes::{Route, TaskTab};
use crate::ui::tone::Tone;
use crate::{t, tf};

/// A folded brief or done-when shows this many lines.
const FOLDED_LINES: usize = 4;

/// The detail block; `id`s are `detail-*` for the driver.
#[derive(Debug, Default)]
pub struct DetailPanel {
    detail: Option<Detail>,
    brief_open: bool,
    done_open: bool,
}

impl DetailPanel {
    /// The task's detail, redrawn from the store. Another task starts folded.
    pub fn set(&mut self, next: Option<Detail>, cx: &mut Context<Self>) {
        if self.detail.as_ref().map(|d| &d.id) != next.as_ref().map(|d| &d.id) {
            self.brief_open = false;
            self.done_open = false;
        }
        if self.detail != next {
            self.detail = next;
            cx.notify();
        }
    }
}

fn line(id: &'static str, text: String, tone: Tone, cx: &App) -> AnyElement {
    div()
        .id(id)
        .test_support()
        .aria_label(SharedString::from(text.clone()))
        .text_xs()
        .text_color(tone.hsla(cx))
        .whitespace_normal()
        .child(text)
        .into_any_element()
}

/// Text that acts on a click: underlined on hover, as the links column's entries.
fn clickable(
    id: impl Into<ElementId>,
    text: String,
    tone: Tone,
    cx: &App,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    div()
        .id(id)
        .text_xs()
        .text_color(tone.hsla(cx))
        .cursor_pointer()
        .hover(gpui_kit::Styled::underline)
        .on_click(on_click)
        .test_support()
        .aria_label(SharedString::from(text.clone()))
        .child(text)
        .into_any_element()
}

/// `⇠ 等 [A]、[B]` with each task a link to its page.
fn task_refs(
    id: &'static str,
    head: String,
    tail: String,
    refs: &[TaskRef],
    cx: &App,
) -> AnyElement {
    let mut row = h_flex()
        .id(id)
        .test_support()
        .aria_label(SharedString::from(format!(
            "{head}{}{tail}",
            refs.iter()
                .map(|r| r.title.as_str())
                .collect::<Vec<_>>()
                .join(t!("、", ", "))
        )))
        .flex_wrap()
        .gap_x_1()
        .text_xs()
        .text_color(Tone::Muted.hsla(cx))
        .child(head);
    for (i, r) in refs.iter().enumerate() {
        let to = r.id.clone();
        let sep = if i + 1 < refs.len() {
            t!("、", ",")
        } else {
            ""
        };
        row = row.child(clickable(
            SharedString::from(format!("{id}-{}", r.id)),
            format!("{}{sep}", r.title),
            Tone::Text,
            cx,
            move |_: &ClickEvent, _, cx| {
                nav::go(
                    Route::Task {
                        id: to.clone(),
                        tab: TaskTab::Work,
                    },
                    cx,
                );
            },
        ));
    }
    if !tail.is_empty() {
        row = row.child(tail);
    }
    row.into_any_element()
}

/// `验收 PASS 6/6（验收者 opus 判定）`: "Evidence PASS" read as if it came from nowhere.
fn verdict(kind: Evidence, text: &str, by: Option<&str>, cx: &App) -> AnyElement {
    let tone = match kind {
        Evidence::Pass => Tone::Success,
        Evidence::Bad => Tone::Caution,
        Evidence::Checking => Tone::Muted,
    };
    if kind == Evidence::Checking {
        return line("detail-evidence", text.to_owned(), tone, cx);
    }
    let by = by.map_or_else(String::new, |b| tf!("（{b} 判定）", " (by {b})"));
    line(
        "detail-evidence",
        tf!("验收 {text}{by}", "Verified {text}{by}"),
        tone,
        cx,
    )
}

impl DetailPanel {
    /// A heading and its text, folded to a few lines when long.
    fn section(
        id: &'static str,
        head: &str,
        body: &str,
        open: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if body.is_empty() {
            return None;
        }
        let long = is_long(body, FOLDED_LINES);
        let text = div()
            .id(id)
            .test_support()
            .aria_label(SharedString::from(body.to_owned()))
            .text_sm()
            .text_color(Tone::Text.hsla(cx))
            .whitespace_normal()
            .child(if long && !open {
                folded(body, FOLDED_LINES)
            } else {
                body.to_owned()
            });
        let brief = id == "detail-brief";
        let toggle = long.then(|| {
            let label = if open {
                t!("收起 ▴", "Show less ▴")
            } else {
                t!("展开 ▾", "Show more ▾")
            };
            clickable(
                SharedString::from(format!("{id}-toggle")),
                label.to_owned(),
                Tone::Muted,
                cx,
                cx.listener(move |this, _: &ClickEvent, _, cx| {
                    if brief {
                        this.brief_open = !this.brief_open;
                    } else {
                        this.done_open = !this.done_open;
                    }
                    cx.notify();
                }),
            )
        });
        Some(
            v_flex()
                .gap_0p5()
                .child(
                    div()
                        .text_xs()
                        .text_color(Tone::Muted.hsla(cx))
                        .child(head.to_owned()),
                )
                .child(text)
                .children(toggle)
                .into_any_element(),
        )
    }
}

impl Render for DetailPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(x) = self.detail.clone() else {
            return v_flex().id("task-detail").into_any_element();
        };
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
            rows.push(task_refs(
                "detail-waits",
                t!("⇠ 等 ", "⇠ waits for ").into(),
                String::new(),
                &x.waits,
                cx,
            ));
        }
        if !x.holds.is_empty() {
            rows.push(task_refs(
                "detail-holds",
                "⇢ ".into(),
                t!(" 在等它", " wait for it").into(),
                &x.holds,
                cx,
            ));
        }
        if let Some((kind, text)) = &x.evidence {
            rows.push(verdict(*kind, text, x.judged_by.as_deref(), cx));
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
        let (brief_open, done_open) = (self.brief_open, self.done_open);
        rows.extend(Self::section(
            "detail-brief",
            t!("任务说明", "Brief"),
            &x.brief,
            brief_open,
            cx,
        ));
        rows.extend(Self::section(
            "detail-acceptance",
            t!("完成条件", "Done when"),
            &x.acceptance,
            done_open,
            cx,
        ));
        v_flex()
            .id("task-detail")
            .gap_1()
            .p_2()
            .children(rows)
            .into_any_element()
    }
}
