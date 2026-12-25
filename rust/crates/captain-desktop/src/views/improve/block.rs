//! The block under a report. Looking costs money and half a minute, so only the person's click
//! asks for it; what was found before is shown at once.

use std::collections::BTreeSet;

use captain_client::CallOptions;
use gpui_kit::component::{Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Entity, FontWeight, IntoElement, Render, SharedString,
    TestSupportExt as _, Window, div, rems,
};
use serde_json::json;

use super::model::{Found, Point, parse};
use crate::store::Store;
use crate::ui::tone::Tone;
use crate::ui::{motion, parts};
use crate::views::captain::mode;
use crate::{t, tf};

pub struct Improve {
    store: Entity<Store>,
    task: Option<String>,
    found: Option<Found>,
    /// The task whose repository is being looked at.
    looking: Option<String>,
    problem: Option<String>,
    /// The points whose reasons are unfolded.
    open: BTreeSet<usize>,
}

impl std::fmt::Debug for Improve {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Improve")
            .field("task", &self.task)
            .finish_non_exhaustive()
    }
}

impl Improve {
    #[must_use]
    pub const fn new(store: Entity<Store>) -> Self {
        Self {
            store,
            task: None,
            found: None,
            looking: None,
            problem: None,
            open: BTreeSet::new(),
        }
    }

    /// The report shows `task`: what was found before, if anything.
    pub fn open(&mut self, task: &str, cx: &mut Context<Self>) {
        if self.task.as_deref() == Some(task) {
            return;
        }
        self.task = Some(task.to_owned());
        (self.found, self.problem) = (None, None);
        self.open.clear();
        self.ask(true, cx);
    }

    fn look(&mut self, cx: &mut Context<Self>) {
        self.looking.clone_from(&self.task);
        self.problem = None;
        self.ask(false, cx);
        cx.notify();
    }

    fn ask(&mut self, saved: bool, cx: &mut Context<Self>) {
        let Some(task) = self.task.clone() else {
            return;
        };
        let mut params = json!({"id": task});
        if saved {
            params["saved"] = json!(true);
        } else if crate::ui::language::english() {
            params["lang"] = json!("en");
        }
        let call = self
            .store
            .read(cx)
            .call("task.improve", &params, &CallOptions::default(), cx);
        cx.spawn(async move |this, cx| {
            let result = call.await;
            let _ = this.update(cx, |b, cx| {
                if !saved && b.looking.as_deref() == Some(task.as_str()) {
                    b.looking = None;
                }
                cx.notify();
                if b.task.as_deref() != Some(task.as_str()) {
                    return;
                }
                match result {
                    // The answer kept from before may come after the new one.
                    Ok(v) if !saved || b.found.is_none() => {
                        b.found = parse(&v);
                        b.open.clear();
                    }
                    Ok(_) => {}
                    // Nobody asked for the kept one, and a daemon before 1.76.0 has none.
                    Err(_) if saved => {}
                    Err(e) => b.problem = Some(crate::views::problem::reason(&e)),
                }
            });
        })
        .detach();
    }

    fn head(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let busy = self.looking.is_some() && self.looking == self.task;
        let (title, line) = match &self.found {
            Some(f) => (f.headline(), f.counted()),
            None => (
                t!("下次怎么更省心", "What could go better").to_owned(),
                t!(
                    "看看这个仓库做过的任务，找出最多 3 处值得改的",
                    "Looks at the tasks of this repository for at most 3 things worth a change"
                )
                .to_owned(),
            ),
        };
        let line = if busy {
            t!(
                "正在看，大约半分钟",
                "Looking, this takes about half a minute"
            )
            .to_owned()
        } else {
            line
        };
        let label = match (busy, &self.found) {
            (true, _) => t!("正在看…", "Looking…"),
            (false, Some(_)) => t!("重新找", "Look again"),
            (false, None) => t!("找一找", "Look"),
        };
        h_flex()
            .flex_wrap()
            .gap_4()
            .child(
                v_flex()
                    .id("improve-head")
                    .test_support()
                    .aria_label(SharedString::from(format!("{title}\n{line}")))
                    .flex_1()
                    .min_w(rems(16.0))
                    .gap_1()
                    .child(
                        div()
                            .text_lg()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(title),
                    )
                    .child(div().text_sm().text_color(Tone::Muted.hsla(cx)).child(line)),
            )
            .child(
                parts::secondary("improve-look", label, cx)
                    .flex_none()
                    .disabled(busy)
                    .on_click(cx.listener(|b, _, _, cx| b.look(cx))),
            )
    }

    fn point(
        &self,
        i: usize,
        p: &Point,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let open = self.open.contains(&i);
        let why = if open {
            t!("收起", "Hide")
        } else {
            t!("为什么", "Why")
        };
        let saving = p.saving();
        let reasons = p.clone();
        v_flex()
            .id(SharedString::from(format!("improve-{i}")))
            .test_support()
            .aria_label(SharedString::from(format!("{} {saving}", p.title)))
            .gap_3()
            .p_4()
            .rounded_lg()
            .border_1()
            .border_color(Tone::Border.hsla(cx))
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_3()
                    .child(
                        div()
                            .flex_1()
                            .min_w(rems(10.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(p.title.clone()),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_sm()
                            .text_color(Tone::Muted.hsla(cx))
                            .child(saving),
                    ),
            )
            .child(steps(t!("现在", "Now"), &p.before, false, cx))
            .child(steps(t!("改后", "After"), &p.after, true, cx))
            .child(
                h_flex()
                    .items_start()
                    .gap_4()
                    .child(div().flex_1().min_w_0().text_sm().child(p.change.clone()))
                    .child(
                        parts::secondary(SharedString::from(format!("improve-why-{i}")), why, cx)
                            .small()
                            .flex_none()
                            .on_click(cx.listener(move |b, _, _, cx| {
                                if !b.open.remove(&i) {
                                    b.open.insert(i);
                                }
                                cx.notify();
                            })),
                    )
                    .children(self.task.clone().filter(|_| p.doable()).map(|task| {
                        let words = p.words(&task);
                        parts::secondary(
                            SharedString::from(format!("improve-do-{i}")),
                            t!("让 Quoll 做", "Let Quoll do it"),
                            cx,
                        )
                        .small()
                        .flex_none()
                        .on_click(parts::once(move |_, _, cx| mode::say(words.clone(), cx)))
                    })),
            )
            .child(motion::fold(
                SharedString::from(format!("improve-reasons-{i}")),
                open,
                window,
                cx,
                move |_, cx| why_so(i, &reasons, cx),
            ))
            .into_any_element()
    }
}

/// Boxes in a row with arrows between them; a long row wraps.
fn steps(name: &'static str, all: &[String], new: bool, cx: &App) -> AnyElement {
    let mut row = h_flex().flex_1().min_w_0().flex_wrap().gap_2();
    for (n, step) in all.iter().enumerate() {
        let arrow = (n > 0).then(|| div().text_color(Tone::Muted.hsla(cx)).child("→"));
        row = row.child(
            // An arrow stays with the box it points at.
            h_flex().gap_2().children(arrow).child(
                div()
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .text_sm()
                    .bg(Tone::Surface.hsla(cx))
                    .when(!new, |d| d.text_color(Tone::Muted.hsla(cx)))
                    .child(step.clone()),
            ),
        );
    }
    h_flex()
        .items_start()
        .gap_3()
        .child(
            div()
                .flex_none()
                .w(rems(2.75))
                .py_1()
                .text_sm()
                .text_color(Tone::Muted.hsla(cx))
                .child(name),
        )
        .child(row)
        .into_any_element()
}

/// What happens now, and the lines of the records it was read from.
fn why_so(i: usize, p: &Point, cx: &App) -> AnyElement {
    v_flex()
        .id(SharedString::from(format!("improve-evidence-{i}")))
        .test_support()
        .aria_label(SharedString::from(p.problem.clone()))
        .gap_2()
        .text_sm()
        .child(p.problem.clone())
        .children(p.evidence.iter().map(|e| {
            div()
                .text_color(Tone::Muted.hsla(cx))
                .child(format!("· {}", e.text))
        }))
        .into_any_element()
}

impl Render for Improve {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let points = self.found.clone().map(|f| f.points);
        let nothing = points.as_ref().is_some_and(Vec::is_empty);
        let problem = self
            .problem
            .as_ref()
            .map(|e| tf!("没看成：{e}", "Could not look: {e}"));
        let mut cards = Vec::new();
        for (i, p) in points.iter().flatten().enumerate() {
            cards.push(self.point(i, p, window, cx));
        }
        v_flex()
            .id("improve")
            .gap_3()
            .pt_6()
            .border_t_1()
            .border_color(Tone::Border.hsla(cx))
            .child(self.head(cx))
            .children(problem.map(|p| {
                div()
                    .id("improve-problem")
                    .test_support()
                    .aria_label(SharedString::from(p.clone()))
                    .text_sm()
                    .text_color(Tone::Failed.hsla(cx))
                    .child(p)
            }))
            .when(nothing, |d| {
                d.child(
                    div()
                        .text_sm()
                        .child(t!("没找到值得改的地方", "Found nothing worth a change")),
                )
            })
            .children(cards)
    }
}
