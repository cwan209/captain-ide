//! The tree of tasks at the left of the plan (Luke 12/25: "put 计划 and 任务树 side by side"): a click
//! on a task shows what the plan says about it, and the plan marks the task it is at. With several
//! levels a list of names looked flat; the tree shows who belongs to whom.

use std::collections::HashMap;
use std::rc::Rc;

use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Entity, ListOffset, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, Pixels, SharedString, Subscription, TestSupportExt as _, Window, div, px,
    relative,
};

use super::page::PlanPage;
use super::sections::{Section, page_of, part_of, way};
use super::split::{Split, given};
use super::table::rows::{TaskRow, rows};
use crate::ui::tone::Tone;
use crate::views::sidebar::menu::Say;
use crate::views::tree::picture::{Note, TreeEvent, TreeView, after};
use crate::{t, tf};

/// The tree and how it stands beside the plan.
#[derive(Default)]
pub(super) struct Beside {
    tree: Option<(String, Entity<TreeView>, [Subscription; 2])>,
    /// Its width at the last paint.
    width: f32,
    /// What it gives the comments while they are open and there is no other room for them. Laid over
    /// the text, they hid the very words they are about (seen 12/25).
    gives: f32,
    /// The line between is being dragged: where the pointer went down, and the width then.
    drag: Option<(Pixels, f32)>,
    /// A task to go to once the plan has been read.
    want: Option<String>,
}

impl PlanPage {
    /// The tree of the main task `root`; a new one when the task was moved to another.
    pub(super) fn grow_tree(&mut self, root: &str, cx: &mut Context<Self>) {
        if self.beside.tree.as_ref().is_some_and(|(r, ..)| r == root) {
            return;
        }
        let page = cx.entity().downgrade();
        let say: Say = Rc::new(move |text, failed, cx| {
            let _ = page.update(cx, |p, cx| p.say((text, failed), cx));
        });
        let (store, listens) = (self.store.clone(), self.task == root);
        let tree = cx.new(|cx| TreeView::new(store, root.to_owned(), say, listens, cx));
        let subs = [
            cx.subscribe(&tree, Self::on_tree),
            cx.observe(&tree, |_, _, cx| cx.notify()),
        ];
        // Someone asked for a task on the tree, or this is the page of one.
        let asked = tree.read(cx).aimed().map(str::to_owned);
        self.beside.want = asked.or_else(|| (self.task != root).then(|| self.task.clone()));
        self.beside.tree = Some((root.to_owned(), tree, subs));
        self.tell_tree(cx);
    }

    /// The tree, when there is more than the main task to show.
    pub(super) fn tree(&self, cx: &App) -> Option<&Entity<TreeView>> {
        let (_, tree, _) = self.beside.tree.as_ref()?;
        tree.read(cx).has_parts().then_some(tree)
    }

    /// What the tree takes from the text.
    pub(super) fn tree_takes(&self, cx: &App) -> f32 {
        self.tree(cx).map_or(0., |_| self.beside.width)
    }

    /// Its width at the last paint, with what it gave the comments.
    pub(super) fn tree_wants(&self) -> f32 {
        self.beside.width + self.beside.gives
    }

    /// The tree gives the open comments room, so they stand beside the text.
    pub(super) fn tree_gives(&self) -> bool {
        self.beside.gives > 0.
    }

    /// The tree's width on a page with this much room, before it gives any to the comments.
    pub(super) fn tree_width(&self, room: Pixels, cx: &App) -> f32 {
        let room = f32::from(room);
        self.tree(cx).map_or(0., |_| {
            cx.try_global::<Split>()
                .map_or_else(|| Split::default().width(room), |s| s.width(room))
        })
    }

    fn on_tree(&mut self, _: Entity<TreeView>, ev: &TreeEvent, cx: &mut Context<Self>) {
        match ev {
            // The next paint goes there: it can look twice for a row that was not drawn yet.
            TreeEvent::Chosen(id) => self.beside.want = Some(id.clone()),
            TreeEvent::Moved(d, onto) => self.table.update(cx, |t, cx| t.moved_onto(d, onto, cx)),
            TreeEvent::Waits(d, onto) => self.table.update(cx, |t, cx| t.waits_for(d, onto, cx)),
        }
        cx.notify();
    }

    /// Goes to the task chosen on the tree, once the plan is there.
    pub(super) fn follow_tree(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.data.nodes.is_empty() {
            return;
        }
        let Some(id) = self.beside.want.take() else {
            return;
        };
        if self.data.node(&id).is_none() {
            return;
        }
        if self.in_sections() || id == self.data.root_id {
            self.choose(page_of(&self.data, &id), cx);
            self.doc.list.scroll_to(ListOffset::default());
            self.mark_on_tree(&id, cx);
        } else {
            self.go_to_task_soon(&id, window, cx);
        }
    }

    /// The task the plan is at, on the tree.
    pub(super) fn mark_on_tree(&self, id: &str, cx: &mut Context<Self>) {
        if let Some(tree) = self.tree(cx).cloned() {
            tree.update(cx, |t, cx| t.mark(id, cx));
        }
    }

    /// The plan went to another section: the tree marks it.
    pub(super) fn mark_section(&self, to: &Section, cx: &mut Context<Self>) {
        let id = match to {
            Section::Overview => self.data.root_id.clone(),
            Section::Part(id) => id.clone(),
        };
        self.mark_on_tree(&id, cx);
    }

    /// Puts on the cards what the plan says about each task.
    pub(super) fn tell_tree(&self, cx: &mut Context<Self>) {
        if let Some((_, tree, _)) = &self.beside.tree {
            let notes = self.notes();
            tree.update(cx, |t, cx| t.set_notes(notes, cx));
        }
    }

    fn notes(&self) -> HashMap<String, Note> {
        let talk = |id: &str| {
            let open = self.talk.iter().filter(|c| !c.resolved && !c.loose);
            let talk = open.filter(|c| self.task_of(c).as_deref() == Some(id));
            let (talk, changed) = (talk.count(), self.marks_on(id));
            let short = [
                (talk > 0).then(|| format!("💬{talk}")),
                (changed > 0).then(|| tf!("改{changed}", "✎{changed}")),
            ];
            let says = [
                (talk > 0).then(|| tf!("{talk} 条评论", "Comments: {talk}")),
                (changed > 0).then(|| tf!("改过 {changed} 处", "Changed: {changed}")),
            ];
            let joined = |words: [Option<String>; 2], by: &str| {
                let words: Vec<_> = words.into_iter().flatten().collect();
                (!words.is_empty()).then(|| words.join(by))
            };
            (joined(says, " · "), joined(short, " "))
        };
        let root = self.data.root_id.clone();
        let (talk_all, talk_short) = talk(&root);
        let whole = Note {
            when: Some(t!("总览 · 为什么做、怎么做", "Overview · why and how").to_owned()),
            talk: talk_all,
            talk_short,
            ..Note::default()
        };
        let all = rows(&self.data);
        let tasks = all.iter().map(|r| {
            let (talk, talk_short) = talk(&r.id);
            let note = Note {
                number: r.number.clone(),
                part: part_of(&self.data, &r.id),
                when: when(r),
                after: (r.after.iter())
                    .map(|a| (a.id.clone(), a.number.clone()))
                    .collect(),
                ready: r.leaf && r.ready && r.after.is_empty(),
                talk,
                talk_short,
            };
            (r.id.clone(), note)
        });
        tasks.chain([(root, whole)]).collect()
    }

    /// The left half: the tree, and under it the decisions of the plan.
    pub(super) fn left(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let tree = self.tree(cx)?.clone();
        Some(
            v_flex()
                .id("plan-tree")
                .test_support()
                .relative()
                .flex_none()
                .w(px(self.beside.width))
                .h_full()
                .border_r_1()
                .border_color(Tone::Border.hsla(cx))
                .child(div().flex_1().min_h_0().child(tree))
                .children(self.decision_entries(cx).map(|d| {
                    div()
                        .id("plan-tree-decisions")
                        .flex_none()
                        .max_h(relative(0.35))
                        .overflow_y_scroll()
                        .child(d)
                }))
                .child(self.line_between(cx))
                .into_any_element(),
        )
    }

    /// How the task chosen on the tree stands, over the text, once work has begun.
    pub(super) fn strip(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let tree = self.tree(cx)?.clone();
        tree.update(cx, |t, cx| t.strip(cx))
    }

    /// The way down to the task the page is about: a click goes up.
    pub(super) fn way_up(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let Section::Part(at) = self.section()? else {
            return None;
        };
        let all = rows(&self.data);
        let above = way(&self.data, &at);
        let mut names = vec![(self.data.root_id.clone(), t!("总览", "Overview").to_owned())];
        names.extend(above.iter().filter(|id| **id != at).filter_map(|id| {
            let r = all.iter().find(|r| r.id == *id)?;
            // A group that waits holds up all in it: that would be out of sight below it.
            let waits = (!r.after.is_empty()).then(|| when(r)).flatten();
            let waits = waits.map_or_else(String::new, |w| format!(" · {w}"));
            Some((id.clone(), format!("{} {}{waits}", r.number, r.title)))
        }));
        let muted = Tone::Muted.hsla(cx);
        let names = names.into_iter().map(|(id, name)| {
            h_flex()
                .min_w_0()
                .gap_1p5()
                .child(
                    div()
                        .id(SharedString::from(format!("plan-up-{id}")))
                        .test_support()
                        .min_w_0()
                        .truncate()
                        .cursor_pointer()
                        .hover(Styled::underline)
                        .child(name)
                        .on_click(cx.listener(move |p, _, _, cx| {
                            p.beside.want = Some(id.clone());
                            cx.notify();
                        })),
                )
                .child("›")
        });
        Some(
            h_flex()
                .flex_none()
                .gap_1p5()
                .px_5()
                .pt_3()
                .text_xs()
                .text_color(muted)
                .children(names)
                .into_any_element(),
        )
    }

    fn line_between(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        div()
            .id("plan-tree-edge")
            .test_support()
            .aria_label(t!("拖动调整任务树宽度", "Drag to resize the task tree"))
            .absolute()
            .top_0()
            .bottom_0()
            .right(px(-3.))
            .w(px(6.))
            .cursor_col_resize()
            .occlude()
            .when(self.beside.drag.is_some(), |d| d.bg(Tone::Focus.hsla(cx)))
            .hover(|s| s.bg(Tone::Selected.hsla(cx)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|p, ev: &MouseDownEvent, _, cx| {
                    p.beside.drag = Some((ev.position.x, p.tree_wants()));
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
    }

    /// Over the whole page, so the pointer can outrun the line.
    pub(super) fn drag_line(
        &mut self,
        ev: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((from, width)) = self.beside.drag else {
            return;
        };
        if ev.pressed_button != Some(MouseButton::Left) {
            return self.drop_line(cx);
        }
        let room = f32::from(self.room(window, cx));
        let width = width + f32::from(ev.position.x - from);
        cx.default_global::<Split>().drag_to(width, room);
        cx.notify();
    }

    pub(super) fn end_drag(&mut self, _: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.drop_line(cx);
    }

    fn drop_line(&mut self, cx: &mut Context<Self>) {
        if self.beside.drag.take().is_some() {
            cx.default_global::<Split>().save();
            cx.notify();
        }
    }

    /// Shares the page out: the plan keeps its width when the comments open, the tree goes narrow.
    pub(super) fn share_out(&mut self, room: Pixels, cx: &App) {
        let own = self.tree_width(room, cx);
        let crowded = self.crowded(room, cx) && self.list_over && self.has_list();
        self.beside.gives = if crowded && self.tree(cx).is_some() {
            given(own, f32::from(room))
        } else {
            0.
        };
        self.beside.width = own - self.beside.gives;
    }
}

/// `等 2、3`, or that nothing stands before it. A task in a group that waits says nothing: the
/// group does.
fn when(r: &TaskRow) -> Option<String> {
    if r.after.is_empty() {
        let now = t!("可以马上开始", "Can start right away");
        return (r.leaf && r.ready).then(|| now.to_owned());
    }
    after(r.after.iter().map(|a| a.number.as_str()))
}
