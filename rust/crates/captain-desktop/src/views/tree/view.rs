//! The tree diagram as a GPUI view: lines painted on a canvas, boxes as real elements so they get
//! hit testing, right-click menus and driver selectors (`node-<task id>`). Only boxes meeting the
//! visible area are built. The same view, with [`Metrics::compact`], is the piece the task page
//! and home embed.
//!
//! Input: wheel pans, ⌘/Ctrl+wheel zooms about the pointer, dragging the background pans, click
//! selects, double-click (or Enter) opens the task, arrows move, `F` fits, `V` switches to the
//! indented list, `+`/`-` zoom.

use std::cell::Cell;
use std::collections::HashSet;
use std::rc::Rc;

use gpui_kit::prelude::*;
use gpui_kit::{
    App, Context, EventEmitter, FocusHandle, Focusable, PathBuilder, Pixels, Point, SharedString,
    TestSupportExt as _, Window, canvas, div, point, px,
};

use super::layout::{Layout, Metrics, layout};
use super::model::{Item, deps, items};
use super::nav::{self, Dir};
use super::viewport::Viewport;
use crate::store::model::{Data, Node};
use crate::ui::menu::{Menu, Pick};
use crate::ui::tone::Tone;
use crate::{t, tf};

mod input;
mod node;

/// Builds a node's right-click menu and what picking an item does (line P's task menu).
pub type MenuHook = Rc<dyn Fn(&Data, &Node) -> Option<(Menu, Pick)>>;

/// What the view asks its host to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TreeEvent {
    /// Double-click or Enter on a box: open that task's page.
    Open(String),
    Selected(String),
}

pub struct TreeView {
    data: Data,
    root: Option<String>,
    folded: HashSet<String>,
    selected: Option<String>,
    view: Viewport,
    metrics: Metrics,
    list: bool,
    /// Fit once the first time the area's size is known.
    fitted: bool,
    focus: FocusHandle,
    /// The area's size from the last paint (screen pixels).
    area: Rc<Cell<(f32, f32)>>,
    /// The area's top-left in window pixels, for zooming about the pointer.
    origin: Rc<Cell<(f32, f32)>>,
    /// Where a background drag last was, while panning.
    drag: Option<Point<Pixels>>,
    menu: Option<MenuHook>,
}

impl std::fmt::Debug for TreeView {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TreeView")
            .field("root", &self.root)
            .field("selected", &self.selected)
            .field("view", &self.view)
            .field("list", &self.list)
            .finish_non_exhaustive()
    }
}

impl EventEmitter<TreeEvent> for TreeView {}

impl Focusable for TreeView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl TreeView {
    /// A diagram of the tree under `root` (every main task when None).
    pub fn new(data: Data, root: Option<String>, metrics: Metrics, cx: &mut Context<Self>) -> Self {
        Self {
            data,
            selected: root.clone(),
            root,
            folded: HashSet::new(),
            view: Viewport::default(),
            metrics,
            list: false,
            fitted: false,
            focus: cx.focus_handle(),
            area: Rc::new(Cell::new((0., 0.))),
            origin: Rc::new(Cell::new((0., 0.))),
            drag: None,
            menu: None,
        }
    }

    #[must_use]
    pub fn with_menu(mut self, hook: MenuHook) -> Self {
        self.menu = Some(hook);
        self
    }

    /// New data from the store; the selection stays if its task is still there.
    pub fn set_data(&mut self, data: Data, cx: &mut Context<Self>) {
        self.data = data;
        if let Some(sel) = &self.selected
            && self.data.node(sel).is_none()
        {
            self.selected = self.root.clone();
        }
        cx.notify();
    }

    #[must_use]
    pub fn selected(&self) -> Option<&str> {
        self.selected.as_deref()
    }

    #[must_use]
    pub fn viewport(&self) -> Viewport {
        self.view
    }

    #[must_use]
    pub fn is_list(&self) -> bool {
        self.list
    }

    fn shown(&self) -> (Vec<Item>, Layout) {
        let it = items(&self.data, self.root.as_deref(), &self.folded);
        let d = deps(&self.data, &it);
        let l = layout(&it, &d, self.metrics);
        (it, l)
    }

    pub fn select(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.selected.as_deref() == Some(id) {
            return;
        }
        self.selected = Some(id.to_owned());
        let (it, l) = self.shown();
        if let Some(i) = it.iter().position(|x| x.id == id)
            && let Some(b) = l.boxes.get(i)
        {
            self.view.follow(*b);
        }
        cx.emit(TreeEvent::Selected(id.to_owned()));
        cx.notify();
    }

    pub fn open(&mut self, id: &str, cx: &mut Context<Self>) {
        cx.emit(TreeEvent::Open(id.to_owned()));
    }

    pub fn toggle_fold(&mut self, id: &str, cx: &mut Context<Self>) {
        if !self.folded.remove(id) {
            self.folded.insert(id.to_owned());
        }
        cx.notify();
    }

    fn step(&mut self, dir: Dir, cx: &mut Context<Self>) {
        let (it, l) = self.shown();
        let (parents, depths) = Layout::shape(&it);
        let from = self
            .selected
            .as_ref()
            .and_then(|s| it.iter().position(|x| &x.id == s));
        let to = match from {
            Some(f) => nav::step(f, dir, &parents, &depths, &l.boxes),
            None => (!it.is_empty()).then_some(0),
        };
        if let Some(id) = to.and_then(|t| it.get(t)).map(|x| x.id.clone()) {
            self.select(&id, cx);
        }
    }

    pub fn fit(&mut self, cx: &mut Context<Self>) {
        let (it, l) = self.shown();
        self.fit_to(&it, &l);
        cx.notify();
    }

    pub fn zoom(&mut self, factor: f32, at: (f32, f32), cx: &mut Context<Self>) {
        self.view.zoom_at(factor, at);
        cx.notify();
    }

    pub fn toggle_list(&mut self, cx: &mut Context<Self>) {
        self.list = !self.list;
        cx.notify();
    }

    /// A tree too big to fit whole keeps the selection in view.
    fn fit_to(&mut self, it: &[Item], l: &Layout) {
        self.view.fit(l.size());
        let sel = self.selected.as_deref();
        if let Some(b) = it
            .iter()
            .position(|x| Some(x.id.as_str()) == sel)
            .and_then(|i| l.boxes.get(i))
        {
            self.view.follow(*b);
        }
    }

    /// Takes the size measured at the last paint; the first known size fits the tree.
    fn sync_area(&mut self, it: &[Item], l: &Layout) {
        let (w, h) = self.area.get();
        if w <= 0. || h <= 0. {
            return;
        }
        self.view.size = (w, h);
        if !self.fitted {
            self.fitted = true;
            self.fit_to(it, l);
        }
    }

    fn diagram(&mut self, it: &[Item], l: &Layout, cx: &mut Context<Self>) -> impl IntoElement {
        let view = self.view;
        let detail = view.detail();
        let line = Tone::Border.hsla(cx);
        let dep = Tone::Muted.hsla(cx);
        let edges: Vec<_> = l.edges.iter().map(|(_, p)| *p).collect();
        let dep_lines: Vec<_> = l.deps.iter().map(|(_, _, p)| *p).collect();
        let (area, origin) = (Rc::clone(&self.area), Rc::clone(&self.origin));
        let lines = canvas(
            move |bounds, _, _| {
                area.set((f32::from(bounds.size.width), f32::from(bounds.size.height)));
                origin.set((f32::from(bounds.origin.x), f32::from(bounds.origin.y)));
            },
            move |bounds, (), window, _| {
                let at = |(x, y): (f32, f32)| {
                    let s = view.to_screen(super::viewport::Rect { x, y, w: 0., h: 0. });
                    bounds.origin + point(px(s.x), px(s.y))
                };
                for (pts, colour, width) in edges
                    .iter()
                    .map(|p| (p, line, 1.5))
                    .chain(dep_lines.iter().map(|p| (p, dep, 1.0)))
                {
                    let mut b = PathBuilder::stroke(px(width * view.scale.max(0.5)));
                    b.move_to(at(pts[0]));
                    for &p in &pts[1..] {
                        b.line_to(at(p));
                    }
                    if let Ok(path) = b.build() {
                        window.paint_path(path, colour);
                    }
                }
            },
        )
        .absolute()
        .size_full();
        let boxes: Vec<_> = view
            .cull(&l.boxes)
            .into_iter()
            .filter_map(|i| {
                let item = it.get(i)?;
                let r = view.to_screen(*l.boxes.get(i)?);
                Some(self.node(item, r, detail, cx).into_any_element())
            })
            .collect();
        div()
            .id("tree-canvas")
            .test_support()
            .relative()
            .flex_1()
            .overflow_hidden()
            .child(lines)
            .children(boxes)
    }

    fn list(&mut self, it: &[Item], cx: &mut Context<Self>) -> impl IntoElement {
        let rows: Vec<_> = it
            .iter()
            .map(|item| self.row(item, cx).into_any_element())
            .collect();
        div()
            .id("tree-list")
            .flex_1()
            .overflow_y_scroll()
            .p_2()
            .children(rows)
    }

    fn footer(&self, cx: &App) -> impl IntoElement {
        let pct = (self.view.scale * 100.).round();
        let text = SharedString::from(if self.list {
            t!(
                "V 回到方框图 · ↑↓ 选 · 回车打开",
                "V back to box diagram · ↑↓ select · Enter opens"
            )
            .to_owned()
        } else {
            tf!(
                "{pct}% · 滚轮平移 · ⌘滚轮缩放 · F 适配 · V 列表 · 双击打开",
                "{pct}% · wheel pans · ⌘wheel zooms · F fits · V list · double-click opens"
            )
        });
        div()
            .id("tree-footer")
            .px_3()
            .py_1()
            .text_xs()
            .text_color(Tone::Muted.hsla(cx))
            .child(text)
    }
}

impl Render for TreeView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (it, l) = self.shown();
        self.sync_area(&it, &l);
        self.view.clamp(l.size());
        let body = if it.is_empty() {
            div()
                .flex_1()
                .p_4()
                .text_color(Tone::Muted.hsla(cx))
                .child(t!("这里还没有任务", "No tasks here yet"))
                .into_any_element()
        } else if self.list {
            self.list(&it, cx).into_any_element()
        } else {
            self.diagram(&it, &l, cx).into_any_element()
        };
        div()
            .id("tree")
            .key_context("TaskTree")
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .bg(Tone::Background.hsla(cx))
            .on_key_down(cx.listener(Self::key_down))
            .on_scroll(cx.listener(Self::wheel))
            .on_mouse_down(gpui_kit::MouseButton::Left, cx.listener(Self::drag_start))
            .on_mouse_move(cx.listener(Self::drag_move))
            .on_mouse_up(gpui_kit::MouseButton::Left, cx.listener(Self::drag_end))
            .child(body)
            .child(self.footer(cx))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
#[path = "view_tests.rs"]
mod tests;
