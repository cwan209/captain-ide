//! One row of the task table, cell by cell: what the task does and what it waits for, the rest behind
//! its arrow. Every cell that can change is clickable; its id is
//! `table-<cell>-<task id>` so tests and driver scripts find it.

use std::rc::Rc;

use gpui_kit::base::MarkdownExtensions;
use gpui_kit::base::text::TextView;
use gpui_kit::component::{Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, ClickEvent, Context, MouseButton, SharedString, TestSupportExt as _, canvas, div,
    px,
};

use super::super::breakdown::{can_break_down, is_asked};
use super::super::edits::{Setting, set};
use super::super::marked::{old_words, tag};
use super::super::marks::Place;
use super::head::chip;
use super::ops::{next_size, size, stop_waiting};
use super::rows::TaskRow;
use super::shape::split;
use super::view::{
    FOLD_W, NUMBER_W, TALK_W, TITLE_MIN, TITLE_W, TableEvent, Target, TaskTable, number_w,
};
use crate::t;
use crate::ui::diagram::with_diagrams;
use crate::ui::parts;
use crate::ui::tone::Tone;
use crate::views::status::Status;
use crate::views::status_mark::FADED;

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
        let archiving = self.data.archiving.contains(&r.id);
        let mut says = format!("{} {}", r.number, r.title);
        if archiving {
            says = format!("{says} {}", Status::Archiving.label());
        }
        // Facts on one line, done-when lines under the title: long checks get the full width.
        let line = v_flex()
            .id(id("row", &r.id))
            .w_full()
            .test_support()
            .aria_label(SharedString::from(says))
            .when(archiving, |d| d.opacity(FADED))
            .gap_1()
            .px_2()
            .py_1p5()
            .text_sm()
            .border_b_1()
            .border_color(Tone::Border.hsla(cx))
            // The part the page is about, in its colour over the whole width.
            .when_some(r.part.filter(|_| self.heads(r)), |d, part| {
                let own = Tone::Part(part).hsla(cx);
                d.rounded_lg()
                    .py_3()
                    .bg(own.opacity(0.16))
                    .border_color(own)
            })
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
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w(px(TITLE_MIN))
                            .overflow_hidden()
                            .gap_1()
                            .child(self.title(r, cx))
                            .children(self.what(r, cx))
                            .children(self.folded_away(r, cx))
                            .children(self.waits(r, cx))
                            .children(self.old_words(r, cx)),
                    )
                    .child(Self::wait_handle(r, cx))
                    .child(if self.alone(&r.id) {
                        div().w(px(FOLD_W)).flex_none().into_any_element()
                    } else {
                        self.fold(r, cx).into_any_element()
                    })
                    .child(Self::talk(r, cx)),
            )
            .children(self.shows_lines(&r.id).then(|| {
                div()
                    .w_full()
                    .pl(px(number_w(r.depth) + 8.))
                    .child(self.details(r, cx))
            }));
        let line = Self::dragging(line, r, cx);
        let line = self.with_menu(line, r, cx);
        let (starts, tid) = (Rc::clone(&self.starts), r.id.clone());
        let start = canvas(
            move |b, _, _| {
                starts.borrow_mut().insert(tid.clone(), b.top());
            },
            |_, (), _, _| (),
        );
        v_flex()
            .w_full()
            .relative()
            .child(start.absolute().size_full())
            .child(line)
            .children(self.new_row(r).map(|further| {
                h_flex()
                    .pl(px(number_w(r.depth) + further))
                    .py_1()
                    .w(px(NUMBER_W + TITLE_W + 200.))
                    .child(self.editor())
            }))
            .into_any_element()
    }

    /// How much further in than this row the new task being typed under it stands, if any.
    fn new_row(&self, r: &TaskRow) -> Option<f32> {
        match &self.editing {
            Some(Target::After(id)) if *id == r.id => Some(0.),
            Some(Target::Child(id)) if *id == r.id => Some(24.),
            _ => None,
        }
    }

    fn title(&self, r: &TaskRow, cx: &mut Context<Self>) -> AnyElement {
        if self.editing == Some(Target::Title(r.id.clone())) {
            return self.editor().into_any_element();
        }
        let (tid, title) = (r.id.clone(), r.title.clone());
        h_flex()
            .gap_2()
            .items_center()
            // One of several ways to split the work: the person picks one.
            .children(r.option.then_some("◇"))
            .child(
                div()
                    .id(id("title", &r.id))
                    .test_support()
                    // Long titles wrap inside the column instead of running over the next (Mac
                    // mini 12/21).
                    .min_w_0()
                    .cursor_text()
                    .font_weight(if r.leaf && self.level(r) > 1 {
                        gpui_kit::FontWeight::MEDIUM
                    } else {
                        gpui_kit::FontWeight::SEMIBOLD
                    })
                    // A group reads as the heading of the tasks in it.
                    .when(!r.leaf, Styled::text_base)
                    // Opened, it stands over headings of its own.
                    .when(self.shows_lines(&r.id), |d| {
                        d.text_lg().font_weight(gpui_kit::FontWeight::SEMIBOLD)
                    })
                    .child(r.title.clone())
                    .on_click(cx.listener(move |t, _, window, cx| {
                        t.start(Target::Title(tid.clone()), &title, window, cx);
                    })),
            )
            .children(self.own_check_mark(r, cx))
            .children(self.group_fold(r, cx))
            // It was under all the rest of an opened task, where nobody looked for it.
            .children(
                self.archiving_word(r, cx)
                    .or_else(|| self.down_button(r, cx)),
            )
            .children(self.mark(r, cx))
            .into_any_element()
    }

    /// What the task does; a click opens the rest of it.
    fn what(&self, r: &TaskRow, cx: &mut Context<Self>) -> Option<AnyElement> {
        // Opened, the brief is there in full.
        if r.says.is_empty() || self.shows_lines(&r.id) {
            return None;
        }
        let tid = r.id.clone();
        Some(
            div()
                .id(id("says", &r.id))
                .test_support()
                .cursor_pointer()
                .line_clamp(2)
                .child(crate::ui::marks::styled(&r.says, cx))
                .on_click(cx.listener(move |t, _, _, cx| t.toggle(&tid, cx)))
                .into_any_element(),
        )
    }

    fn size(r: &TaskRow, cx: &mut Context<Self>) -> impl IntoElement {
        let tid = r.id.clone();
        div()
            .id(id("size", &r.id))
            .test_support()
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

    /// Size, model and effort, each a click away from the next choice.
    fn settings(&self, r: &TaskRow, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let size = Self::size(r, cx).into_any_element();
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
        let check = self.own_check_cell(r, cx);
        let label = |text: &'static str| div().text_color(Tone::Muted.hsla(cx)).child(text);
        h_flex()
            .flex_wrap()
            .gap_1()
            .text_xs()
            // No agent works on a group: what is set there is for the tasks in it.
            .when(r.leaf, |d| {
                d.child(label(t!("大小", "Size")))
                    .child(size)
                    .child(label(t!("· 模型", "· Model")))
            })
            .when(!r.leaf, |d| {
                d.child(label(t!(
                    "组里的任务默认用：模型",
                    "Default for its tasks: model"
                )))
            })
            .child(cell("model", &r.model, Setting::Model, &MODELS))
            .child(label(t!("· 思考力度", "· Effort")))
            .child(cell("effort", &r.effort, Setting::Effort, &EFFORTS))
            .children(check.map(|c| {
                h_flex()
                    .gap_1()
                    .child(label(t!("· 验收", "· Check")))
                    .child(c)
            }))
    }

    /// "New" or "changed", beside the title.
    fn mark(&self, r: &TaskRow, cx: &mut Context<Self>) -> Option<AnyElement> {
        let place = Place::Task(r.id.clone());
        let (spot, open) = self.marks.at(&place)?;
        let has_old = !spot.was.is_empty();
        let tag = tag(id("mark", &r.id), spot, open, cx).when(has_old, |d| {
            d.on_click(cx.listener(move |t, _, _, cx| {
                t.marks.toggle(&place);
                cx.notify();
            }))
        });
        Some(tag.into_any_element())
    }

    fn old_words(&self, r: &TaskRow, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (spot, open) = self.marks.at(&Place::Task(r.id.clone()))?;
        open.then(|| old_words(&id("mark", &r.id), spot, cx).into_any_element())
    }

    /// The tasks that have to finish first, by name.
    fn waits(&self, r: &TaskRow, cx: &mut Context<Self>) -> Option<AnyElement> {
        let muted = Tone::Muted.hsla(cx);
        let waits = !r.after.is_empty();
        let ready = r.leaf && r.ready;
        let down = is_asked(&self.data, &r.id);
        if !waits && !ready && !down {
            return None;
        }
        let line = h_flex()
            .flex_wrap()
            .gap_1()
            .text_xs()
            .text_color(muted)
            .children(waits.then(|| t!("等", "After")))
            .children(r.after.iter().map(|a| {
                let (waiting, first) = (r.id.clone(), a.id.clone());
                chip(&a.number, &a.title, a.part, cx).child(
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
            .children(
                waits
                    .then(|| {
                        if r.leaf {
                            t!("做完", "")
                        } else {
                            // Said once here, not again in every row of the group.
                            t!("做完，里面的任务才开始", "before any task in it starts")
                        }
                    })
                    .filter(|w| !w.is_empty()),
            )
            .children(down.then(|| {
                div()
                    .text_color(Tone::Caution.hsla(cx))
                    .child(t!("已让负责人看怎么拆", "The leader looks at it"))
            }))
            .children(ready.then(|| {
                div()
                    .text_color(Tone::Success.hsla(cx))
                    .child(t!("可以马上开始", "Can start right away"))
            }));
        Some(line.into_any_element())
    }

    /// Everything else about the task that the person decides on: what is done and how, when it is
    /// done, how it runs.
    fn details(&self, r: &TaskRow, cx: &mut Context<Self>) -> impl IntoElement {
        // Over its text, so larger and stronger than it (Luke 12/25: "标题反而小了").
        let head = |text: &'static str| {
            div()
                .text_base()
                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                .child(text)
        };
        v_flex()
            .w_full()
            .gap_1()
            .px_3()
            .py_2()
            .rounded_md()
            .bg(Tone::Surface.hsla(cx).opacity(0.4))
            .children(self.brief(r, cx).map(|b| {
                v_flex()
                    .w_full()
                    .gap_1()
                    .pb_1()
                    .child(div().id(id("told", &r.id)).test_support().child(b))
            }))
            .child(head(t!("Acceptance Criteria", "Acceptance Criteria")))
            .child(self.lines(r, cx))
            .child(div().pt_1().child(self.settings(r, cx)))
    }

    fn lines(&self, r: &TaskRow, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = Tone::Muted.hsla(cx);
        let mut col = v_flex().w_full().min_w_0().gap_0p5();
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
                        t!(
                            "+ 写 Acceptance Criteria（还没有）",
                            "+ Add Acceptance Criteria (none yet)"
                        )
                    } else {
                        t!("+ 一条", "+ line")
                    })
                    .on_click(cx.listener(move |t, _, window, cx| {
                        t.start(Target::NewLine(tid.clone()), "", window, cx);
                    })),
            )
        }
    }

    fn archiving_word(&self, r: &TaskRow, cx: &Context<Self>) -> Option<AnyElement> {
        self.data.archiving.contains(&r.id).then(|| {
            div()
                .flex_none()
                .text_xs()
                .text_color(Tone::Muted.hsla(cx))
                .child(Status::Archiving.label())
                .into_any_element()
        })
    }

    /// 继续拆分.
    fn down_button(&self, r: &TaskRow, cx: &mut Context<Self>) -> Option<AnyElement> {
        let n = self.data.node(&r.id)?;
        let asked = is_asked(&self.data, &r.id);
        let label = if asked {
            t!("已交给负责人拆", "The leader has it")
        } else {
            t!("继续拆分", "Break down")
        };
        let tid = r.id.clone();
        can_break_down(&self.data, n).then(|| {
            parts::secondary(id("down", &r.id), label, cx)
                .xsmall()
                .disabled(asked)
                .flex_none()
                .tooltip(t!(
                    "让负责人把它拆成几个子任务",
                    "Have the leader split it into a few subtasks"
                ))
                .on_click(cx.listener(move |_, _, _, cx| {
                    cx.emit(TableEvent::BreakDown(tid.clone()));
                }))
                .into_any_element()
        })
    }

    /// Opens and closes the rest of the task.
    fn fold(&self, r: &TaskRow, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let open = self.shows_lines(&r.id);
        let tid = r.id.clone();
        div()
            .id(id("fold", &r.id))
            .test_support()
            .aria_label(if open {
                t!("收起", "Show less")
            } else {
                t!(
                    "完成条件、说明、模型",
                    "Acceptance criteria, brief and model"
                )
            })
            .tooltip(parts::whole(if open {
                t!("收起", "Show less")
            } else {
                t!(
                    "完成条件、说明、模型",
                    "Acceptance criteria, brief and model"
                )
            }))
            .w(px(FOLD_W))
            .flex_none()
            .cursor_pointer()
            // The only sign that there is more to a task: small and grey, nobody saw it.
            .text_lg()
            .line_height(gpui_kit::rems(1.25))
            .text_color(Tone::Text.hsla(cx))
            .child(if open { "▾" } else { "▸" })
            .on_click(cx.listener(move |t, _, _, cx| t.toggle(&tid, cx)))
    }

    fn toggle(&mut self, id: &str, cx: &mut Context<Self>) {
        if !self.open.remove(id) {
            self.open.insert(id.to_owned());
        }
        cx.notify();
    }

    /// The brief as far as it is for the person. What only its agent needs is one comment away: the
    /// plan's writer has it and answers.
    fn brief(&self, r: &TaskRow, cx: &mut Context<Self>) -> Option<AnyElement> {
        let whole = &self.data.node(&r.id)?.brief;
        let brief = captain_protocol::for_the_person(whole).0.trim();
        let left_out = whole.len() - whole.trim_start().len();
        let (this, picked) = (cx.entity().downgrade(), cx.entity().downgrade());
        let task = r.id.clone();
        (!brief.is_empty()).then(|| {
            TextView::markdown(id("brief", &r.id), brief.to_owned())
                // Task text is plain words, not HTML: `<name>` must show as written.
                .markdown_extensions(with_diagrams(MarkdownExtensions::default().raw_html(false)))
                .selectable(true)
                // An agent wrote it: the page decides what a link may open.
                .on_link_click(move |url, ev, _, cx| {
                    if !ev.is_right_click() {
                        let url = url.to_string();
                        let _ = this.update(cx, |_, cx| cx.emit(TableEvent::Link(url)));
                    }
                })
                // The page says selecting words is how to comment, and here nothing happened (12/25).
                .on_selection_change(move |sel, _, cx| {
                    let Some((words, at)) =
                        sel.and_then(|s| Some((s.source_range.clone()?, s.position)))
                    else {
                        return;
                    };
                    let words = words.start + left_out..words.end + left_out;
                    let words = TableEvent::Words(task.clone(), words, at);
                    let _ = picked.update(cx, |_, cx| cx.emit(words));
                })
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
