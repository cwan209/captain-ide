//! The row's right-click menu and its two drags: ⠿ moves a row to the place of the one it is
//! dropped on, ⇢ makes the row wait for the one it is dropped on.

use std::rc::Rc;

use gpui_kit::component::h_flex;
use gpui_kit::prelude::*;
use gpui_kit::{App, Context, SharedString, TestSupportExt as _, Window, div, px};

use super::super::actions::{approve, check, pick};
use super::super::breakdown::{can_break_down, is_asked};
use super::super::data::PlanNode;
use super::super::edits::{Setting, set, starts_alone};
use super::links::{take_out, take_out_question};
use super::ops::{Edit, wait_for};
use super::rows::{TaskRow, children};
use super::shape::{indent, merge, outdent, place_at, shift};
use super::view::{FOLD_W, TableEvent, Target, TaskTable, number_w};
use crate::ui::menu::{Menu, MenuExt, Pick};
use crate::ui::parts;
use crate::ui::tone::Tone;
use crate::{t, tf};

/// A row being dragged by ⠿.
#[derive(Debug, Clone)]
pub struct RowDrag {
    id: String,
    label: SharedString,
}

/// A row's ⇢ being dragged to the task it should wait for.
#[derive(Debug, Clone)]
pub struct WaitDrag {
    id: String,
    label: SharedString,
}

fn chip(label: &SharedString, cx: &App) -> impl IntoElement {
    div()
        .px_2()
        .py_1()
        .rounded_md()
        .border_1()
        .border_color(Tone::Border.hsla(cx))
        .bg(Tone::Surface.hsla(cx))
        // Drawn by itself, so it takes no colour from the page: it was black on black.
        .text_color(Tone::Text.hsla(cx))
        .text_sm()
        .child(label.clone())
}

impl Render for RowDrag {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        chip(&self.label, cx)
    }
}

impl Render for WaitDrag {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        chip(&self.label, cx)
    }
}

impl TaskTable {
    pub(super) fn number(r: &TaskRow, cx: &mut Context<Self>) -> impl IntoElement {
        let drag = RowDrag {
            id: r.id.clone(),
            label: SharedString::from(format!("{} {}", r.number, r.title)),
        };
        h_flex()
            .w(px(number_w(r.depth)))
            .flex_none()
            .gap_1()
            .text_color(Tone::Muted.hsla(cx))
            .child(
                div()
                    .id(SharedString::from(format!("table-grip-{}", r.id)))
                    .test_support()
                    .aria_label(t!("拖动换位置", "Drag to move"))
                    .cursor_grab()
                    .child("⠿")
                    .on_drag(drag, |d, _, _, cx| cx.new(|_| d.clone())),
            )
            .child(
                div()
                    .when_some(r.part, |d, p| d.text_color(Tone::Part(p).hsla(cx)))
                    .child(r.number.clone()),
            )
    }

    pub(super) fn wait_handle(r: &TaskRow, cx: &mut Context<Self>) -> impl IntoElement {
        let drag = WaitDrag {
            id: r.id.clone(),
            label: SharedString::from(tf!("「{}」等…", "“{}” waits for…", r.title)),
        };
        div()
            .id(SharedString::from(format!("table-waitdrag-{}", r.id)))
            .test_support()
            .aria_label(t!("拖到另一行：等它做完", "Drag onto a row: wait for it"))
            .w(px(FOLD_W))
            .flex_none()
            .cursor_grab()
            .text_color(Tone::Muted.hsla(cx))
            .tooltip(parts::whole(t!(
                "拖到另一行：等它做完",
                "Drag onto a row: wait for it"
            )))
            .child("⇢")
            .on_drag(drag, |d, _, _, cx| cx.new(|_| d.clone()))
    }

    /// A row dropped on a task elsewhere on the page.
    pub(in crate::views::plan) fn moved_onto(
        &self,
        d: &RowDrag,
        onto: &str,
        cx: &mut Context<Self>,
    ) {
        let ev = self.dropped(&d.id, onto, place_at);
        cx.emit(ev);
    }

    pub(in crate::views::plan) fn waits_for(
        &self,
        d: &WaitDrag,
        onto: &str,
        cx: &mut Context<Self>,
    ) {
        let ev = self.dropped(&d.id, onto, wait_for);
        cx.emit(ev);
    }

    /// Both drags land on whole rows.
    pub(super) fn dragging<E: InteractiveElement>(
        row: E,
        r: &TaskRow,
        cx: &mut Context<Self>,
    ) -> E {
        let (onto, onto2) = (r.id.clone(), r.id.clone());
        row.drag_over::<RowDrag>(|s, _, _, cx| s.bg(Tone::Selected.hsla(cx)))
            .drag_over::<WaitDrag>(|s, _, _, cx| s.bg(Tone::Selected.hsla(cx)))
            .on_drop(cx.listener(move |t, d: &RowDrag, _, cx| {
                let ev = t.dropped(&d.id, &onto, place_at);
                cx.emit(ev);
            }))
            .on_drop(cx.listener(move |t, d: &WaitDrag, _, cx| {
                let ev = t.dropped(&d.id, &onto2, wait_for);
                cx.emit(ev);
            }))
    }

    fn dropped(
        &self,
        moving: &str,
        onto: &str,
        f: impl Fn(
            &super::super::data::PlanData,
            &PlanNode,
            &PlanNode,
        ) -> Result<super::super::actions::Action, String>,
    ) -> TableEvent {
        match (self.data.node(moving), self.data.node(onto)) {
            (Some(m), Some(o)) => match f(&self.data, m, o) {
                Ok(a) => TableEvent::Edit(a.into()),
                Err(why) => TableEvent::Notice(why, true),
            },
            _ => TableEvent::Notice(t!("任务已经不在了", "That task is gone").into(), true),
        }
    }

    pub(super) fn with_menu<E: MenuExt + IntoElement + 'static>(
        &self,
        row: E,
        r: &TaskRow,
        cx: &mut Context<Self>,
    ) -> gpui_kit::AnyElement {
        let Some(n) = self.data.node(&r.id).cloned() else {
            return row.into_any_element();
        };
        let next = self.next_sibling(&n);
        let merged = next.as_ref().map(|b| merge(&self.data, &n, b));
        let asked = take_out_question(&self.data, &n);
        let going = |id: &str| self.data.archiving.contains(id);
        let mut menu = Menu::new();
        if starts_alone(&self.data, &n) {
            menu = menu
                .item("approve", t!("批准并开始", "Approve and start"), Some('g'))
                .disabled(going(&n.id))
                .separator();
        }
        menu = menu
            .item(
                "comment",
                t!("评论这个任务", "Comment on this task"),
                Some('c'),
            )
            .item(
                "form",
                t!("编辑说明、完成条件…", "Edit brief, acceptance criteria…"),
                Some('e'),
            )
            .item(
                "after",
                t!("在下面加一个任务", "Add a task below"),
                Some('a'),
            )
            .item("child", t!("加子任务", "Add a subtask"), Some('s'))
            .item(
                "breakdown",
                t!("让负责人继续拆分", "Have the leader break it down"),
                Some('b'),
            )
            .disabled(
                going(&n.id) || !can_break_down(&self.data, &n) || is_asked(&self.data, &n.id),
            )
            .separator()
            .item(
                "merge",
                t!("和下一个合并", "Merge with the next"),
                Some('m'),
            );
        menu = match &merged {
            Some(Ok(e)) => menu.confirm(e.ask.clone().unwrap_or_default()),
            // Picked, it says why not: greyed out, it only looked broken.
            Some(Err(_)) => menu,
            None => menu.disabled(true),
        };
        if going(&n.id) || next.as_ref().is_some_and(|b| going(&b.id)) {
            menu = menu.disabled(true);
        }
        let menu = menu
            .item("up", t!("上移", "Move up"), Some('u'))
            .item("down", t!("下移", "Move down"), Some('j'))
            .item(
                "in",
                t!("放进上一个任务里（降一级）", "Into the task above (indent)"),
                Some('i'),
            )
            .item(
                "out",
                t!("移出来（升一级）", "Out of its parent (outdent)"),
                Some('o'),
            )
            .separator()
            .item("model-haiku", t!("模型 haiku", "Model haiku"), Some('1'))
            .item("model-sonnet", t!("模型 sonnet", "Model sonnet"), Some('2'))
            .item("model-opus", t!("模型 opus", "Model opus"), Some('3'))
            .item("model-default", t!("模型 默认", "Model default"), Some('0'))
            .separator()
            .item("check", t!("检查这个拆分", "Check this split"), Some('k'))
            .item("pick", t!("选这个方案", "Pick this option"), Some('p'))
            .disabled(!n.is_option)
            .item(
                "delete",
                if n.phase == "draft" {
                    t!("删除", "Delete")
                } else {
                    t!("归档", "Archive")
                },
                Some('d'),
            )
            .confirm(asked.clone())
            .disabled(going(&n.id));
        let this = cx.entity().downgrade();
        let pick_it: Pick = Rc::new(move |which, window: &mut Window, cx: &mut App| {
            let (n, merged) = (n.clone(), merged.clone());
            let _ = this.update(cx, |t, cx| {
                if which == "delete" {
                    return t.delete_picked(&n, &asked, cx);
                }
                t.picked(which, &n, merged, window, cx);
            });
        });
        row.captain_menu(Rc::new(menu), pick_it).into_any_element()
    }

    fn next_sibling(&self, n: &PlanNode) -> Option<PlanNode> {
        let kids = children(&self.data, n.parent_id.as_deref()?);
        let i = kids.iter().position(|k| k.id == n.id)?;
        kids.get(i + 1).map(|k| (*k).clone())
    }

    fn picked(
        &mut self,
        which: &str,
        n: &PlanNode,
        merged: Option<Result<Edit, String>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.menu_row = None;
        cx.notify();
        let d = &self.data;
        let edit: Result<Edit, String> = match which {
            "comment" => return cx.emit(TableEvent::Comment(n.id.clone())),
            "form" => return cx.emit(TableEvent::Form(n.id.clone())),
            "after" => return self.start(Target::After(n.id.clone()), "", window, cx),
            "child" => return self.start(Target::Child(n.id.clone()), "", window, cx),
            "breakdown" => return cx.emit(TableEvent::BreakDown(n.id.clone())),
            "merge" => merged.unwrap_or_else(|| {
                Err(t!("下面没有同级任务", "No task below at this level").into())
            }),
            "up" => shift(d, n, true).map(Into::into),
            "down" => shift(d, n, false).map(Into::into),
            "in" => indent(d, n).map(Into::into),
            "out" => outdent(d, n).map(Into::into),
            "model-haiku" => Ok(set(n, Setting::Model, Some("haiku")).into()),
            "model-sonnet" => Ok(set(n, Setting::Model, Some("sonnet")).into()),
            "model-opus" => Ok(set(n, Setting::Model, Some("opus")).into()),
            "model-default" => Ok(set(n, Setting::Model, None).into()),
            "check" => Ok(check(self.split_of(n)).into()),
            "approve" => Ok(approve(d, n).into()),
            "pick" => pick(n).map(Into::into).ok_or_else(String::new),
            _ => return,
        };
        cx.emit(match edit {
            Ok(mut e) => {
                // Asked in the menu already.
                e.ask = None;
                TableEvent::Edit(e)
            }
            Err(why) if why.is_empty() => return,
            Err(why) => TableEvent::Notice(why, true),
        });
    }

    /// The person said yes to `asked`, about `n` as it was then. If the task or what is under it has
    /// changed since, the answer was to another question (P2, 12/22).
    fn delete_picked(&mut self, n: &PlanNode, asked: &str, cx: &mut Context<Self>) {
        self.menu_row = None;
        cx.notify();
        let same = self
            .data
            .node(&n.id)
            .is_some_and(|x| x.version == n.version && take_out_question(&self.data, x) == asked);
        cx.emit(if same {
            TableEvent::Edit(take_out(&self.data, n))
        } else {
            let why = tf!(
                "没有动「{}」：它刚被别处改过，看一眼再决定",
                "“{}” was left alone: it was just changed elsewhere, so look again first",
                n.title
            );
            TableEvent::Notice(why, true)
        });
    }

    /// K (#109) checks the split under a task, or its parent's split for a leaf, as the TUI does.
    fn split_of<'a>(&'a self, n: &'a PlanNode) -> &'a PlanNode {
        let leaf = children(&self.data, &n.id).is_empty();
        match n.parent_id.as_deref().and_then(|p| self.data.node(p)) {
            Some(up) if leaf => up,
            _ => n,
        }
    }
}
