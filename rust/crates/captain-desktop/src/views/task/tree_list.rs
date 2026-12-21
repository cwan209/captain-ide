//! The workspace tab's compact tree: one clickable row per task ([`super::rows`]), the shared task
//! menu on right-click ([`super::menu::calls::ui_menu`]), ↑/↓ to move, ←/→ to fold. It owns no
//! daemon state: the page hands it the store's [`Data`] and acts on its [`TreeEvent`]s.

use std::collections::HashSet;
use std::rc::Rc;

use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    ClickEvent, Context, EventEmitter, FocusHandle, Focusable, KeyDownEvent, SharedString,
    TestSupportExt as _, Window, div, px,
};

use super::menu::Item;
use super::menu::calls::ui_menu;
use super::rows::{Row, rows, step};
use crate::store::model::Data;
use crate::t;
use crate::ui::menu::MenuExt as _;
use crate::ui::tone::Tone;

/// What the page does about a row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TreeEvent {
    Select(String),
    /// Double-click: show its agent's terminal and give it the keyboard.
    Open(String),
    /// A task menu entry was picked (after its confirm question, if it has one).
    Menu(String, Item),
    /// `v`: the box-and-line diagram of this task's tree (as in the TUI).
    Diagram(String),
}

#[derive(Debug)]
pub struct TreeList {
    data: Rc<Data>,
    root: String,
    sel: String,
    folded: HashSet<String>,
    focus: FocusHandle,
}

impl EventEmitter<TreeEvent> for TreeList {}

impl Focusable for TreeList {
    fn focus_handle(&self, _: &gpui_kit::App) -> FocusHandle {
        self.focus.clone()
    }
}

impl TreeList {
    pub fn new(data: Rc<Data>, root: impl Into<String>, cx: &mut Context<Self>) -> Self {
        let root = root.into();
        Self {
            data,
            sel: root.clone(),
            root,
            folded: HashSet::new(),
            focus: cx.focus_handle(),
        }
    }

    /// The store changed: redraw from its new state. A selection whose task went away falls back
    /// to the root.
    pub fn set_data(&mut self, data: Rc<Data>, cx: &mut Context<Self>) {
        self.data = data;
        if self.data.node(&self.sel).is_none() {
            self.sel.clone_from(&self.root);
        }
        cx.notify();
    }

    #[must_use]
    pub fn selected(&self) -> &str {
        &self.sel
    }

    #[must_use]
    pub fn rows(&self) -> Vec<Row> {
        rows(&self.data, &self.root, &self.folded)
    }

    pub fn select(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.sel != id && self.data.node(id).is_some() {
            id.clone_into(&mut self.sel);
            cx.emit(TreeEvent::Select(self.sel.clone()));
            cx.notify();
        }
    }

    pub fn toggle_fold(&mut self, id: &str, cx: &mut Context<Self>) {
        if !self.folded.remove(id) {
            self.folded.insert(id.to_owned());
        }
        cx.notify();
    }

    fn key(&mut self, ev: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let m = &ev.keystroke.modifiers;
        if m.control || m.alt || m.platform || m.function {
            return;
        }
        let rows = self.rows();
        match ev.keystroke.key.as_str() {
            "up" | "down" => {
                let delta = if ev.keystroke.key == "up" { -1 } else { 1 };
                if let Some(id) = step(&rows, &self.sel, delta) {
                    self.select(&id, cx);
                }
            }
            "left" => {
                let has_kids = rows.iter().any(|r| r.id == self.sel && r.parent);
                if has_kids && self.folded.insert(self.sel.clone()) {
                    cx.notify();
                } else if let Some(p) = self.data.node(&self.sel).and_then(|n| n.parent_id.clone())
                {
                    self.select(&p, cx);
                }
            }
            "right" => {
                if self.folded.remove(&self.sel) {
                    cx.notify();
                }
            }
            "enter" => cx.emit(TreeEvent::Open(self.sel.clone())),
            "v" => cx.emit(TreeEvent::Diagram(self.sel.clone())),
            _ => return,
        }
        cx.stop_propagation();
    }

    fn row(&self, r: &Row, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let selected = r.id == self.sel;
        let id = r.id.clone();
        let mark = r.status.shape();
        let tone = r.status.tone();
        let fold = if !r.parent {
            " "
        } else if r.folded {
            "▸"
        } else {
            "▾"
        };
        let menu = self
            .data
            .node(&r.id)
            .map(|n| Rc::new(ui_menu(&self.data, n)));
        let this = cx.entity().downgrade();
        let (click_id, fold_id, menu_id) = (id.clone(), id.clone(), id.clone());
        let mut meta = Vec::new();
        if r.waits > 0 {
            meta.push(format!("⇠{}", r.waits));
        }
        if let Some((done, total)) = r.progress {
            meta.push(format!("{done}/{total}"));
        }
        meta.extend(r.cost.clone());
        let label = format!("{} {}", r.title, r.status.label());
        let row = h_flex()
            .id(SharedString::from(format!("task-row-{id}")))
            .test_support()
            .aria_label(SharedString::from(label))
            .w_full()
            .h(px(26.))
            .pl(px(8.
                + 14.
                    * f32::from(u16::try_from(r.depth).unwrap_or(u16::MAX))))
            .pr_2()
            .gap_1()
            .text_sm()
            .when(selected, |d| d.bg(Tone::Selected.hsla(cx)))
            .on_click(cx.listener(move |this, ev: &ClickEvent, window, cx| {
                this.focus.focus(window, cx);
                this.select(&click_id, cx);
                if ev.click_count() >= 2 {
                    cx.emit(TreeEvent::Open(click_id.clone()));
                }
            }))
            .child(
                div()
                    .id(SharedString::from(format!("task-fold-{id}")))
                    .test_support()
                    .aria_label(if r.folded {
                        t!("展开", "Expand")
                    } else {
                        t!("折叠", "Collapse")
                    })
                    .w(px(12.))
                    .text_color(Tone::Muted.hsla(cx))
                    .child(fold)
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        cx.stop_propagation();
                        this.toggle_fold(&fold_id, cx);
                    })),
            )
            .child(div().w(px(14.)).text_color(tone.hsla(cx)).child(mark))
            .child(div().flex_1().truncate().child(r.title.clone()))
            .child(
                div()
                    .text_xs()
                    .text_color(Tone::Muted.hsla(cx))
                    .child(meta.join(" · ")),
            );
        match menu {
            Some(menu) => row
                .captain_menu(
                    menu,
                    Rc::new(move |picked, _, cx| {
                        let Some(item) = Item::from_id(picked) else {
                            return;
                        };
                        let id = menu_id.clone();
                        let _ = this.update(cx, |_, cx| cx.emit(TreeEvent::Menu(id, item)));
                    }),
                )
                .into_any_element(),
            None => row.into_any_element(),
        }
    }
}

impl Render for TreeList {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let rows = self.rows();
        let children: Vec<_> = rows.iter().map(|r| self.row(r, cx)).collect();
        v_flex()
            .id("task-tree")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            .size_full()
            .overflow_y_scroll()
            .py_1()
            .children(children)
    }
}
