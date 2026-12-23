//! One row of the task table, cell by cell. Every cell that can change is clickable; its id is
//! `table-<cell>-<task id>` so tests and driver scripts find it.

use gpui_kit::base::text::TextView;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, ClickEvent, Context, MouseButton, SharedString, TestSupportExt as _, div, px,
};

use super::super::edits::{Setting, set};
use super::ops::{next_size, size, stop_waiting};
use super::rows::TaskRow;
use super::shape::split;
use super::view::{
    MODEL_W, NUMBER_W, SIZE_W, TALK_W, TITLE_MIN, TITLE_W, TableEvent, Target, TaskTable, WAITS_W,
    indent,
};
use crate::ui::tone::Tone;
use crate::{t, tf};

const MODELS: [&str; 3] = ["haiku", "sonnet", "opus"];
const EFFORTS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];

/// The choice after `now` in `all`, then back to the default (`None`) after the last.
pub(super) fn next(all: &'static [&'static str], now: Option<&str>) -> Option<&'static str> {
    match now.and_then(|e| all.iter().position(|x| *x == e)) {
        None => all.first().copied(),
        Some(i) => all.get(i + 1).copied(),
    }
}

fn id(cell: &str, task: &str) -> SharedString {
    SharedString::from(format!("table-{cell}-{task}"))
}

impl TaskTable {
    pub(super) fn row(&self, r: &TaskRow, cx: &mut Context<Self>) -> AnyElement {
        // Facts on one line, done-when lines under the title: long checks get the full width.
        let line = v_flex()
            .id(id("row", &r.id))
            .w_full()
            .test_support()
            .aria_label(SharedString::from(format!("{} {}", r.number, r.title)))
            .gap_1()
            .px_2()
            .py_1p5()
            .text_sm()
            .border_b_1()
            .border_color(Tone::Border.hsla(cx))
            .when(self.menu_row.as_deref() == Some(r.id.as_str()), |d| {
                d.bg(Tone::Selected.hsla(cx))
            })
            .on_mouse_down(MouseButton::Right, {
                let tid = r.id.clone();
                cx.listener(move |t, _, _, cx| {
                    t.menu_row = Some(tid.clone());
                    cx.notify();
                })
            })
            .child(
                h_flex()
                    .w_full()
                    .items_start()
                    .gap_2()
                    .child(Self::number(r, cx))
                    .child(self.title(r, cx))
                    .child(Self::size(r, cx))
                    .child(Self::model(r, cx))
                    .child(Self::waits(r, cx))
                    .child(Self::talk(r, cx)),
            )
            .child(
                div()
                    .w_full()
                    .pl(px(NUMBER_W) + indent(r.depth) + px(26.))
                    .child(self.lines(r, cx))
                    .children(self.code(r)),
            );
        let line = Self::dragging(line, r, cx);
        let line = self.with_menu(line, r, cx);
        v_flex()
            .w_full()
            .child(line)
            .children(self.new_row(r).map(|depth| {
                h_flex()
                    .pl(px(NUMBER_W) + indent(depth))
                    .py_1()
                    .w(px(NUMBER_W + TITLE_W + 200.))
                    .child(self.editor())
            }))
            .into_any_element()
    }

    /// The depth of the new task being typed under this row, if any.
    fn new_row(&self, r: &TaskRow) -> Option<usize> {
        match &self.editing {
            Some(Target::After(id)) if *id == r.id => Some(r.depth),
            Some(Target::Child(id)) if *id == r.id => Some(r.depth + 1),
            _ => None,
        }
    }

    fn title(&self, r: &TaskRow, cx: &mut Context<Self>) -> impl IntoElement {
        // Shapes, not colours: ◇ an option, ○ a draft, ● approved.
        let shape = if r.option {
            "◇"
        } else if r.draft {
            "○"
        } else {
            "●"
        };
        let (tid, title) = (r.id.clone(), r.title.clone());
        let text: AnyElement = if self.editing == Some(Target::Title(r.id.clone())) {
            div()
                .flex_1()
                .min_w_0()
                .child(self.editor())
                .into_any_element()
        } else {
            div()
                .id(id("title", &r.id))
                .test_support()
                .flex_1()
                // Long titles wrap inside the column instead of running over 大小 (Mac mini 12/21).
                .min_w_0()
                .cursor_text()
                .font_weight(gpui_kit::FontWeight::MEDIUM)
                .child(r.title.clone())
                .on_click(cx.listener(move |t, _, window, cx| {
                    t.start(Target::Title(tid.clone()), &title, window, cx);
                }))
                .into_any_element()
        };
        v_flex()
            .flex_1()
            .min_w(px(TITLE_MIN))
            .overflow_hidden()
            .pl(indent(r.depth))
            .child(h_flex().gap_1().items_start().child(shape).child(text))
            .children(r.batch.clone().map(|b| {
                div()
                    .pl_4()
                    .text_xs()
                    .text_color(Tone::Muted.hsla(cx))
                    .child(b)
            }))
    }

    fn size(r: &TaskRow, cx: &mut Context<Self>) -> impl IntoElement {
        let tid = r.id.clone();
        div()
            .id(id("size", &r.id))
            .test_support()
            .w(px(SIZE_W))
            .flex_none()
            .cursor_pointer()
            .text_color(if r.size.is_some() {
                Tone::Text.hsla(cx)
            } else {
                Tone::Muted.hsla(cx)
            })
            .child(r.size.clone().unwrap_or_else(|| "–".into()))
            .on_click(cx.listener(move |t, _, _, cx| {
                if let Some(n) = t.data.node(&tid) {
                    let a = size(n, next_size(n.size.as_deref()));
                    cx.emit(TableEvent::Edit(a.into()));
                }
            }))
    }

    fn model(r: &TaskRow, cx: &mut Context<Self>) -> impl IntoElement {
        let cell =
            |name: &str, c: &super::rows::Cell, what: Setting, all: &'static [&'static str]| {
                let tid = r.id.clone();
                div()
                    .id(id(name, &r.id))
                    .test_support()
                    .cursor_pointer()
                    .text_color(if c.own {
                        Tone::Text.hsla(cx)
                    } else {
                        Tone::Muted.hsla(cx)
                    })
                    .child(c.text.clone())
                    .on_click(cx.listener(move |t, _, _, cx| {
                        if let Some(n) = t.data.node(&tid) {
                            let now = match what {
                                Setting::Model => n.model.as_deref(),
                                Setting::Effort => n.effort.as_deref(),
                            };
                            cx.emit(TableEvent::Edit(set(n, what, next(all, now)).into()));
                        }
                    }))
            };
        v_flex()
            .w(px(MODEL_W))
            .flex_none()
            .child(cell("model", &r.model, Setting::Model, &MODELS))
            .child(cell("effort", &r.effort, Setting::Effort, &EFFORTS))
    }

    fn waits(r: &TaskRow, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = Tone::Muted.hsla(cx);
        v_flex()
            .w(px(WAITS_W))
            .flex_none()
            .gap_0p5()
            .children(r.after.iter().map(|a| {
                let (waiting, first) = (r.id.clone(), a.id.clone());
                h_flex()
                    .gap_1()
                    .child(div().child(format!("⇠ {}", a.number)))
                    .child(
                        div()
                            .id(SharedString::from(format!(
                                "table-unwait-{}-{}",
                                r.id, a.id
                            )))
                            .test_support()
                            .aria_label(SharedString::from(format!(
                                "{} {}",
                                t!("不再等", "Stop waiting for"),
                                a.title
                            )))
                            .cursor_pointer()
                            .text_color(muted)
                            .child("×")
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.emit(TableEvent::Edit(stop_waiting(&waiting, &first).into()));
                            })),
                    )
            }))
            .child(Self::wait_handle(r, cx))
    }

    fn lines(&self, r: &TaskRow, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = Tone::Muted.hsla(cx);
        let mut col = v_flex().w_full().min_w_0().gap_0p5();
        if self.folds() {
            col = col.child(self.fold(r, cx));
        }
        if !self.shows_lines(&r.id) {
            return col;
        }
        for (i, l) in r.lines.iter().enumerate() {
            let (tid, text) = (r.id.clone(), l.text.clone());
            let body: AnyElement =
                if self.editing == Some(Target::Line(r.id.clone(), i, l.text.clone())) {
                    div().flex_1().child(self.editor()).into_any_element()
                } else {
                    div()
                        .id(SharedString::from(format!("table-line-{}-{i}", r.id)))
                        .test_support()
                        .flex_1()
                        .min_w_0()
                        .cursor_text()
                        .child(crate::ui::marks::styled(&l.text, cx))
                        .on_click(cx.listener(move |t, _, window, cx| {
                            t.start(
                                Target::Line(tid.clone(), i, text.clone()),
                                &text,
                                window,
                                cx,
                            );
                        }))
                        .into_any_element()
                };
            let tid = r.id.clone();
            col = col.child(
                h_flex()
                    .w_full()
                    .gap_1()
                    .items_start()
                    .child(div().text_color(muted).child("•"))
                    .child(body)
                    .children((i > 0).then(|| {
                        div()
                            .id(SharedString::from(format!("table-split-{}-{i}", r.id)))
                            .test_support()
                            .aria_label(t!(
                                "从这条起拆成新任务",
                                "Split off a new task from this line"
                            ))
                            .cursor_pointer()
                            .text_xs()
                            .text_color(muted)
                            .child("✂")
                            .on_click(cx.listener(move |t, _, _, cx| {
                                let ev = match t.data.node(&tid).map(|n| split(&t.data, n, i)) {
                                    Some(Ok(e)) => TableEvent::Edit(e),
                                    Some(Err(why)) => TableEvent::Notice(why, true),
                                    None => return,
                                };
                                cx.emit(ev);
                            }))
                    })),
            );
        }
        let tid = r.id.clone();
        if self.editing == Some(Target::NewLine(r.id.clone())) {
            col.child(self.editor())
        } else {
            col.child(
                div()
                    .id(id("addline", &r.id))
                    .test_support()
                    .cursor_pointer()
                    .text_xs()
                    .text_color(muted)
                    .child(if r.lines.is_empty() {
                        t!("+ 写验收条（还没有）", "+ Add done-when (none yet)")
                    } else {
                        t!("+ 一条", "+ line")
                    })
                    .on_click(cx.listener(move |t, _, window, cx| {
                        t.start(Target::NewLine(tid.clone()), "", window, cx);
                    })),
            )
        }
    }

    /// How many done-when lines there are; a click opens them, with the code of the task's brief.
    fn fold(&self, r: &TaskRow, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let mark = if self.shows_lines(&r.id) {
            "▾"
        } else {
            "▸"
        };
        let n = r.lines.len();
        let tid = r.id.clone();
        div()
            .id(id("fold", &r.id))
            .test_support()
            .cursor_pointer()
            .text_xs()
            .text_color(Tone::Muted.hsla(cx))
            .child(tf!("{mark} {n} 条完成条件", "{mark} done-when: {n}"))
            .on_click(cx.listener(move |t, _, _, cx| {
                if !t.open.remove(&tid) {
                    t.open.insert(tid.clone());
                }
                cx.notify();
            }))
    }

    /// The few lines of code that show what the task changes, from its brief.
    fn code(&self, r: &TaskRow) -> Option<AnyElement> {
        let brief = &self.data.node(&r.id)?.brief;
        let code = super::rows::code_in(brief);
        (self.folds() && self.shows_lines(&r.id) && !code.is_empty()).then(|| {
            div()
                .py_1()
                .child(TextView::markdown(id("code", &r.id), code).selectable(true))
                .into_any_element()
        })
    }

    fn talk(r: &TaskRow, cx: &mut Context<Self>) -> impl IntoElement {
        let (tid, talked) = (r.id.clone(), r.open_comments > 0);
        div()
            .id(id("talk", &r.id))
            .test_support()
            .aria_label(if talked {
                t!("看这个任务的评论", "Show this task's comments")
            } else {
                t!("评论这个任务", "Comment on this task")
            })
            .w(px(TALK_W))
            .flex_none()
            .cursor_pointer()
            .text_color(Tone::Muted.hsla(cx))
            .child(if talked {
                format!("💬{}", r.open_comments)
            } else {
                "＋".into() // lang: as-is
            })
            .on_click(cx.listener(move |_, ev: &ClickEvent, _, cx| {
                cx.emit(if talked {
                    TableEvent::Talk(tid.clone(), ev.position())
                } else {
                    TableEvent::Comment(tid.clone())
                });
            }))
    }
}
