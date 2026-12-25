//! The picture beside a plan (Luke 12/25): what the plan says about each task is on its card, and a
//! click on a card shows that task in the plan. The details are behind a button there, since they
//! cover a third of the picture; a task that waits for the person brings them up with its question.

use std::collections::HashMap;

use gpui_kit::component::{Sizable as _, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, EventEmitter, SharedString, TestSupportExt as _, div, px};

use super::{Picture, TreeView};
use crate::ui::parts;
use crate::ui::tone::Tone;
use crate::views::plan::table::{RowDrag, WaitDrag};
use crate::views::status::Status;
use crate::views::status_mark::StatusMark;
use crate::views::tree::flow::{around, columns};
use crate::views::tree::items::{chain, items, nests};
use crate::views::tree::shape::Rect;
use crate::{t, tf};

/// What the plan says about one task.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Note {
    /// Its number in the plan: `3.1`.
    pub number: String,
    /// The part it is in, which gives the colour.
    pub part: Option<u8>,
    /// When it can start, for a task that has not: `等 2、3`.
    pub when: Option<String>,
    /// What it waits for in the plan, each by id and number, done or not.
    pub after: Vec<(String, String)>,
    /// Nothing stands before it: it can start as soon as the plan is approved.
    pub ready: bool,
    /// Comments and changes on it: `1 条评论`.
    pub talk: Option<String>,
    /// The same for a row of the list, where the title needs the room: `💬1`.
    pub talk_short: Option<String>,
}

/// `等 2、3`; nothing without a number.
pub fn after<'a>(numbers: impl Iterator<Item = &'a str>) -> Option<String> {
    let numbers: Vec<_> = numbers.collect();
    let numbers = (!numbers.is_empty()).then(|| numbers.join(t!("、", ", ")))?;
    Some(tf!("等 {numbers}", "After {numbers}"))
}

/// What the person did on the picture that the plan beside it follows.
#[derive(Debug, Clone)]
pub enum TreeEvent {
    Chosen(String),
    /// A row of the plan's table was dropped on this task.
    Moved(RowDrag, String),
    /// So was a row's ⇢.
    Waits(WaitDrag, String),
}

impl EventEmitter<TreeEvent> for TreeView {}

/// The picture's side of it.
#[derive(Debug, Default)]
pub(super) struct Beside {
    /// By task. `None` when no plan is beside the picture.
    notes: Option<HashMap<String, Note>>,
    /// The person wants the details of whatever is chosen.
    details: bool,
    /// The person opened or shut something, or went somewhere: no more opening by itself.
    touched: bool,
    /// To bring into sight once the picture has a size.
    due: Option<String>,
    /// The task that was clicked while it waited for the person: its question shows by itself.
    asked: Option<String>,
}

impl TreeView {
    /// What the plan beside the picture says, by task.
    pub fn set_notes(&mut self, notes: HashMap<String, Note>, cx: &mut Context<Self>) {
        if self.beside.notes.as_ref() != Some(&notes) {
            self.beside.notes = Some(notes);
            // What fits is another shape beside a plan.
            self.picture = None;
            cx.notify();
        }
    }

    pub(super) fn note(&self, id: &str) -> Option<&Note> {
        self.beside.notes.as_ref()?.get(id)
    }

    pub(super) fn beside_plan(&self) -> bool {
        self.beside.notes.is_some()
    }

    /// The task chosen on the picture.
    #[must_use]
    pub fn chosen(&self) -> Option<&str> {
        self.selected.as_deref()
    }

    /// Where the tree was asked to go before a plan was beside it.
    #[must_use]
    pub fn aimed(&self) -> Option<&str> {
        self.chosen().or(self.looking.as_deref())
    }

    /// Whether there is more to show than the main task.
    #[must_use]
    pub fn has_parts(&self) -> bool {
        self.data.children(&self.root).next().is_some()
    }

    /// The plan went to this task by itself. Says nothing back.
    pub fn mark(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.selected.as_deref() == Some(id) || self.data.node(id).is_none() {
            return;
        }
        self.choose(Some(id.to_owned()), cx);
        self.bring(id, cx);
    }

    pub(super) fn touched(&mut self) {
        self.beside.touched = true;
    }

    /// Opens as many levels as have room. A level cut off at the edge shows nothing but numbers
    /// (Luke 12/25: "三层以上就不太清晰了"); it opens when its group is chosen.
    pub(super) fn open_what_fits(&mut self, width: f32) {
        if !self.beside_plan() || self.beside.touched || width <= 0. {
            return;
        }
        let columns = match columns(width) {
            // Below each other there is no edge to be cut off at.
            0 | 1 => usize::MAX,
            n => n,
        };
        // The main task and the group's own column come before its subtasks'.
        let fits = |id: &String| chain(&self.data, id).len() + 3 <= columns;
        let nests = nests(&self.data, &self.root);
        self.opened = nests.into_iter().filter(fits).collect();
    }

    /// Shows a task between the one it is in and its own subtasks, at every level alike.
    pub(super) fn bring(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.area.get().w <= 0. {
            self.beside.due = Some(id.to_owned());
            return;
        }
        if id != self.root {
            self.touched();
            self.opened.extend(chain(&self.data, id));
            // In a list a click only chooses: its rows would jump under the pointer.
            if !self.lists(cx) && self.data.children(id).next().is_some() {
                self.opened.insert(id.to_owned());
            }
            self.picture = None;
        }
        self.looking = None;
        let (scene, p) = (self.scene(), self.picture());
        if self.lists(cx) {
            self.scroll_to_row(id, &p);
            cx.notify();
            return;
        }
        // Not all of that may have room: its subtasks come before the task above it, the task itself
        // first of all.
        for near in [p.near(id, true), p.near(id, false)].into_iter().flatten() {
            self.camera.show(near, 0., &scene);
        }
        self.reveal(id);
        cx.notify();
    }

    pub(super) fn bring_due(&mut self, cx: &mut Context<Self>) {
        if self.area.get().w > 0.
            && let Some(id) = self.beside.due.take()
        {
            self.bring(&id, cx);
        }
    }

    /// The plan stays at the task that is chosen.
    pub(super) fn shut_beside(&mut self, id: &str, cx: &mut Context<Self>) {
        self.touched();
        self.looking = None;
        self.reveal(id);
        cx.notify();
    }

    fn drafting(&self) -> bool {
        let root = self.data.node(&self.root);
        root.is_some_and(|n| n.phase == "draft")
    }

    /// Whether the chosen task's details lie over the picture.
    pub(super) fn details_show(&self) -> bool {
        let Some(id) = &self.selected else {
            return false;
        };
        if !self.beside_plan() || self.beside.details {
            return true;
        }
        self.beside.asked.as_ref() == Some(id) && self.waits_for_person(id)
    }

    fn waits_for_person(&self, id: &str) -> bool {
        let asks = |n| Status::of(&self.data, n) == Status::NeedsYou;
        // A plan to approve has its own bar over the page.
        !self.drafting() && self.data.node(id).is_some_and(asks)
    }

    /// The person chose this task on the picture.
    pub(super) fn clicked(&mut self, id: &str, cx: &mut Context<Self>) {
        self.beside.asked = Some(id.to_owned());
        cx.emit(TreeEvent::Chosen(id.to_owned()));
    }

    pub(super) fn close_details(&mut self, cx: &mut Context<Self>) {
        if !self.beside_plan() {
            return self.choose(None, cx);
        }
        self.beside.details = false;
        self.beside.asked = None;
        cx.notify();
    }

    /// Over the plan's text: how the chosen subtask stands once work has begun, and the ways to its
    /// details and its page.
    pub fn strip(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let id = self.selected.clone().filter(|id| *id != self.root)?;
        let all = items(&self.data, &self.root, &self.opened);
        let item = all.iter().find(|i| i.id == id)?;
        if item.status == Status::Draft {
            return None;
        }
        let details = if self.details_show() {
            t!("收起详情", "Hide details")
        } else {
            t!("详情", "Details")
        };
        let words = (item.says.clone()).unwrap_or_else(|| item.status.label().to_owned());
        let of = id.clone();
        Some(
            h_flex()
                .id("tree-strip")
                .test_support()
                .aria_label(SharedString::from(words.clone()))
                .flex_none()
                .flex_wrap()
                .gap_2()
                .px_5()
                .py_2()
                .border_b_1()
                .border_color(Tone::Border.hsla(cx))
                .text_sm()
                .child(StatusMark::new("tree-strip-mark", item.status).size(px(14.)))
                .child(div().flex_1().min_w_0().truncate().child(words))
                .child(
                    parts::secondary("tree-details", details, cx)
                        .small()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if this.details_show() {
                                this.close_details(cx);
                            } else {
                                this.beside.details = true;
                                this.reveal(&of);
                                cx.notify();
                            }
                        })),
                )
                .child(
                    parts::secondary("tree-open-work", t!("打开工作区", "Open workspace"), cx)
                        .small()
                        .on_click(cx.listener(move |_, _, _, cx| Self::open_page(&id, cx))),
                )
                .into_any_element(),
        )
    }

    /// A row of the plan's table dropped on a card moves there or waits for it.
    pub(super) fn takes_rows<E: InteractiveElement>(el: E, id: &str, cx: &Context<Self>) -> E {
        let (onto, wait) = (id.to_owned(), id.to_owned());
        el.drag_over::<RowDrag>(|s, _, _, cx| s.bg(Tone::Selected.hsla(cx)))
            .drag_over::<WaitDrag>(|s, _, _, cx| s.bg(Tone::Selected.hsla(cx)))
            .on_drop(cx.listener(move |_, d: &RowDrag, _, cx| {
                cx.emit(TreeEvent::Moved(d.clone(), onto.clone()));
            }))
            .on_drop(cx.listener(move |_, d: &WaitDrag, _, cx| {
                cx.emit(TreeEvent::Waits(d.clone(), wait.clone()));
            }))
    }
}

impl Picture {
    /// The task's card with its subtasks; `above`: from where the card of the task above it begins.
    fn near(&self, id: &str, above: bool) -> Option<Rect> {
        let at = self.items.iter().position(|x| x.id == id)?;
        let mine = |i: usize| i == at || self.items[i].parent == Some(at);
        let boxes = self.layout.boxes.iter().enumerate();
        let boxes: Vec<_> = boxes.filter(|(i, _)| mine(*i)).map(|(_, b)| *b).collect();
        let mut near = around(&boxes);
        if let Some(above) = self.items[at]
            .parent
            .filter(|_| above)
            .map(|p| self.layout.boxes[p])
        {
            near.w += near.x - above.x;
            near.x = above.x;
        }
        Some(near)
    }
}
