//! The tree picture on screen: lines painted on a canvas, cards as real elements so
//! they get clicks, right-click menus and driver selectors (`node-<task id>`), a camera over all
//! of it, and the chosen task's details beside it.
//!
//! Input: wheel and drag move, ⌘/Ctrl+wheel zooms about the pointer, a click chooses, a
//! double-click (or Enter) opens, Space opens and shuts a task's subtasks in place, arrows go to
//! the next card, `F` or a double-click beside the cards shows everything, `+`/`-` zoom.

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::Duration;

use gpui_kit::component::v_flex;
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Context, Entity, FocusHandle, Focusable, Global, Pixels, Point, Subscription,
    TestSupportExt as _, UniformListScrollHandle, Window, div,
};

use super::camera::{Camera, SMALLEST, Scene};
use super::flow::{AT_LEAST, Layout, around, beside, layout};
use super::items::{Item, chain, items, nests, waits};
use super::shape::{Flow, Rect};
use crate::app::nav;
use crate::app::routes::{Route, TaskTab};
use crate::store::model::Data;
use crate::store::{Changed, Store};
use crate::t;
use crate::ui::tone::Tone;
use crate::views::asks::view::Cards;
use crate::views::sidebar::menu::Say;
use crate::views::status::Status;
use crate::views::task::detail_view::DetailPanel;

mod input;
mod list;
mod node;
mod overlay;
mod plan;
mod scene;

pub use plan::{Note, TreeEvent, after};

/// The task [`show`] was last asked for and the tree of it has not shown yet.
#[derive(Default)]
struct Wanted(Option<String>);

impl Global for Wanted {}

/// Goes to the tree the task `id` is in and brings it into sight there.
pub fn show(id: &str, cx: &mut App) {
    let root = nav::store(cx).read(cx).data().root_of(id).to_owned();
    cx.set_global(Wanted(Some(id.to_owned())));
    let to = Route::Task {
        id: root,
        tab: TaskTab::Plan,
    };
    nav::go(to, cx);
}

/// How long the dot of a finished task runs.
const RUN: Duration = Duration::from_millis(700);

/// What is drawn for the current data, worked out once per change and not once per frame.
struct Picture {
    items: Vec<Item>,
    layout: Layout,
    flow: Flow,
    width: f32,
}

/// A press on the picture that may become a drag.
struct Drag {
    last: Point<Pixels>,
    moved: bool,
}

/// A task that just got done: a dot runs from it along its lines.
struct Dot {
    from: String,
    key: usize,
}

pub struct TreeView {
    data: Data,
    root: String,
    opened: HashSet<String>,
    /// Those a draft opened by itself: once each, so that one the person shut stays shut.
    unfolded: HashSet<String>,
    selected: Option<String>,
    /// The opened task the camera aims at; the whole tree when none.
    looking: Option<String>,
    camera: Camera,
    /// The app's text size at the last paint, 1 when normal. The boxes hold text, so they follow it.
    text: f32,
    /// The next frame shows a move of the pointer itself, so the camera may not lag behind it.
    direct: bool,
    hover: Option<String>,
    picture: Option<Rc<Picture>>,
    /// Where each box was last drawn: what opens comes out of there.
    drawn: HashMap<String, Rect>,
    dots: Vec<Dot>,
    dots_made: usize,
    drag: Option<Drag>,
    focus: FocusHandle,
    /// The picture's place in the window at the last paint.
    area: Rc<Cell<Rect>>,
    store: Entity<Store>,
    /// Where the right-click menu says how it went.
    say: Say,
    listens: bool,
    detail: Entity<DetailPanel>,
    /// What the chosen task waits on the person for.
    asks: Option<Entity<Cards>>,
    beside: plan::Beside,
    /// Where the list is scrolled to.
    rows: UniformListScrollHandle,
    _subs: [Subscription; 2],
}

impl std::fmt::Debug for TreeView {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TreeView")
            .field("root", &self.root)
            .field("selected", &self.selected)
            .field("looking", &self.looking)
            .field("camera", &self.camera)
            .finish_non_exhaustive()
    }
}

impl Focusable for TreeView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl TreeView {
    /// The tree of the main task `root`: a plan still to be read with all its layers, any other one
    /// with its subtasks shut. It `listens` to [`show`] on the page of the main task, where that goes:
    /// the kept page of a subtask would take the word from it.
    pub fn new(
        store: Entity<Store>,
        root: String,
        say: Say,
        listens: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        let subs = [
            cx.subscribe(&store, |this, store, _: &Changed, cx| {
                let data = store.read(cx).data().clone();
                this.set_data(data, cx);
            }),
            cx.observe_global::<Wanted>(Self::show_wanted),
        ];
        let detail = cx.new(|cx| {
            let mut d = DetailPanel::new(store.clone(), cx);
            d.set_say(Rc::clone(&say));
            d
        });
        let mut this = Self {
            data: store.read(cx).data().clone(),
            root,
            opened: HashSet::new(),
            unfolded: HashSet::new(),
            selected: None,
            looking: None,
            camera: Camera::default(),
            text: 1.,
            direct: false,
            hover: None,
            picture: None,
            drawn: HashMap::new(),
            dots: Vec::new(),
            dots_made: 0,
            drag: None,
            focus: cx.focus_handle(),
            area: Rc::new(Cell::new(Rect::default())),
            store,
            say,
            listens,
            detail,
            asks: None,
            beside: plan::Beside::default(),
            rows: UniformListScrollHandle::new(),
            _subs: subs,
        };
        this.open_draft();
        this.show_wanted(cx);
        this
    }

    /// The layers of a plan are what the person reviews, so a draft shows them, also the ones its
    /// leader adds while the picture is up.
    fn open_draft(&mut self) {
        if self
            .data
            .node(&self.root)
            .is_some_and(|n| n.phase == "draft")
        {
            for id in nests(&self.data, &self.root) {
                if self.unfolded.insert(id.clone()) {
                    self.opened.insert(id);
                }
            }
        }
    }

    fn show_wanted(&mut self, cx: &mut Context<Self>) {
        let mine = |id: &String| self.listens && self.data.root_of(id) == self.root;
        let wanted = cx.try_global::<Wanted>().and_then(|w| w.0.clone());
        if let Some(id) = wanted.filter(mine) {
            cx.set_global(Wanted(None));
            self.show(&id, cx);
        }
    }

    /// New data from the store. What the person chose and opened stays while its task is there.
    fn set_data(&mut self, data: Data, cx: &mut Context<Self>) {
        let before = self.picture.take();
        let gone = |id: &String| data.node(id).is_none();
        self.opened.retain(|id| !gone(id));
        self.looking.take_if(|id| gone(id));
        self.data = data;
        self.open_draft();
        let now = self.picture();
        for item in before.iter().flat_map(|p| &p.items) {
            let done = |i: &&Item| i.id == item.id && i.status == Status::Done;
            // One that could not be archived is done again, not just now.
            let was = matches!(item.status, Status::Done | Status::Archiving);
            if !was && now.items.iter().any(|i| done(&i)) {
                self.run_dot(item.id.clone(), cx);
            }
        }
        let chosen = self.selected.take();
        self.choose(chosen.filter(|id| self.data.node(id).is_some()), cx);
        cx.notify();
    }

    fn run_dot(&mut self, from: String, cx: &mut Context<Self>) {
        self.dots_made += 1;
        let key = self.dots_made;
        self.dots.push(Dot { from, key });
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(RUN + Duration::from_millis(100))
                .await;
            let _ = this.update(cx, |this, cx| {
                this.dots.retain(|d| d.key != key);
                cx.notify();
            });
        })
        .detach();
    }

    /// Items and places for the data, what is open and the width there is for boxes of this size.
    fn picture(&mut self) -> Rc<Picture> {
        let width = self.area.get().w / self.text;
        if let Some(p) = &self.picture
            && (p.width - width).abs() < 0.5
        {
            return Rc::clone(p);
        }
        self.open_what_fits(width);
        let items = items(&self.data, &self.root, &self.opened);
        let waits = waits(&self.data, &items);
        let (flow, layout) = if self.beside_plan() {
            beside(&items, &waits, width)
        } else {
            let flow = Flow::of(width);
            (flow, layout(&items, &waits, flow))
        };
        let p = Rc::new(Picture {
            items,
            layout,
            flow,
            width,
        });
        self.picture = Some(Rc::clone(&p));
        p
    }

    fn scene(&mut self) -> Scene {
        let p = self.picture();
        let area = self.area.get();
        Scene {
            all: p.layout.all,
            at: self.looking.as_deref().and_then(|id| p.place(id)),
            area: (area.w, area.h),
            flow: p.flow,
            least: if self.beside_plan() {
                AT_LEAST
            } else {
                SMALLEST
            },
            text: self.text,
        }
    }

    /// Chooses a task: its details open beside the picture. None closes them.
    fn choose(&mut self, id: Option<String>, cx: &mut Context<Self>) {
        let detail = id
            .as_deref()
            .and_then(|id| self.data.node(id))
            .map(|n| crate::views::task::detail::detail(&self.data, n));
        self.detail.update(cx, |d, cx| d.set(detail, cx));
        if self.selected != id || (id.is_some() && self.asks.is_none()) {
            let under = id.clone();
            self.asks = under.map(|id| cx.new(|cx| Cards::new(Some(id), cx)));
        }
        self.selected = id;
        cx.notify();
    }

    fn select(&mut self, id: &str, cx: &mut Context<Self>) {
        self.choose(Some(id.to_owned()), cx);
        self.clicked(id, cx);
        if self.beside_plan() {
            self.bring(id, cx);
        } else {
            self.reveal(id);
        }
    }

    fn reveal(&mut self, id: &str) {
        let scene = self.scene();
        let p = self.picture();
        if let Some(r) = p.card_at(id) {
            // The least move that keeps it beside its details.
            let covered = if self.details_show() {
                overlay::covers(scene.area.0)
            } else {
                0.
            };
            self.camera.show(r, covered, &scene);
        }
    }

    /// Aims at an opened task, or at the whole tree.
    fn look(&mut self, id: Option<String>, cx: &mut Context<Self>) {
        self.looking = id;
        self.camera = Camera::default();
        cx.notify();
    }

    fn unfold(&mut self, id: &str, cx: &mut Context<Self>) {
        self.opened.extend(chain(&self.data, id));
        self.opened.insert(id.to_owned());
        self.picture = None;
        if self.beside_plan() {
            return self.bring(id, cx);
        }
        self.leave(cx);
        self.look(Some(id.to_owned()), cx);
    }

    fn fold(&mut self, id: &str, cx: &mut Context<Self>) {
        self.opened.remove(id);
        self.picture = None;
        if self.beside_plan() {
            return self.shut_beside(id, cx);
        }
        self.leave(cx);
        let above = chain(&self.data, id).pop();
        self.look(above, cx);
    }

    /// The details make room for what opens or shuts.
    fn leave(&mut self, cx: &mut Context<Self>) {
        self.choose(None, cx);
    }

    fn toggle(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.opened.contains(id) {
            self.fold(id, cx);
        } else if id != self.root && self.data.children(id).next().is_some() {
            self.unfold(id, cx);
        }
    }

    fn all_open(&self) -> bool {
        nests(&self.data, &self.root)
            .iter()
            .all(|id| self.opened.contains(id))
    }

    fn toggle_all(&mut self, cx: &mut Context<Self>) {
        if self.all_open() {
            self.opened.clear();
        } else {
            self.opened = nests(&self.data, &self.root).into_iter().collect();
        }
        self.touched();
        self.picture = None;
        self.look(None, cx);
    }

    /// Brings `id` into sight, wherever in the tree it is: a task with subtasks opened and filling
    /// the view, any other one chosen among those around it.
    fn show(&mut self, id: &str, cx: &mut Context<Self>) {
        if id == self.root || self.data.node(id).is_none() {
            return self.look(None, cx);
        }
        if self.beside_plan() {
            return self.select(id, cx);
        }
        if self.data.children(id).next().is_some() {
            return self.unfold(id, cx);
        }
        let above = chain(&self.data, id);
        self.opened.extend(above.iter().cloned());
        self.picture = None;
        self.look(above.last().cloned(), cx);
        self.select(id, cx);
    }

    /// What a double-click does.
    fn enter(&mut self, id: &str, cx: &mut Context<Self>) {
        if id != self.root && self.data.children(id).next().is_some() {
            self.unfold(id, cx);
        } else {
            Self::open_page(id, cx);
        }
    }

    /// The task's own page, at its work: this is the picture of all of it already.
    fn open_page(id: &str, cx: &mut Context<Self>) {
        nav::go(Route::task(id), cx);
    }
}

impl Picture {
    /// The task `id` with all that is drawn under it.
    fn place(&self, id: &str) -> Option<Rect> {
        let top = self.items.iter().position(|x| x.id == id)?;
        let mut within = vec![false; self.items.len()];
        let mut boxes = Vec::new();
        // Parents come first.
        for (i, item) in self.items.iter().enumerate().skip(top) {
            within[i] = i == top || item.parent.is_some_and(|p| within[p]);
            if within[i] {
                boxes.push(self.layout.boxes[i]);
            }
        }
        Some(around(&boxes))
    }

    /// The card of the task `id`.
    fn card_at(&self, id: &str) -> Option<Rect> {
        let i = self.items.iter().position(|x| x.id == id)?;
        self.layout.boxes.get(i).copied()
    }
}

impl Render for TreeView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.text = crate::ui::text_size::scale(window);
        self.bring_due(cx);
        let p = self.picture();
        let empty = p.items.is_empty();
        let picture = if empty {
            div()
                .p_4()
                .text_color(Tone::Muted.hsla(cx))
                .child(t!("这里还没有任务", "No tasks here yet"))
                .into_any_element()
        } else if self.lists(cx) {
            self.list(&p, cx).into_any_element()
        } else {
            self.draw(&p, window, cx).into_any_element()
        };
        v_flex()
            .id("tree")
            .test_support()
            .key_context("TaskTree")
            .track_focus(&self.focus)
            .size_full()
            .bg(Tone::Background.hsla(cx))
            .on_key_down(cx.listener(Self::key_down))
            .when(!empty, |d| d.child(self.bar(cx)))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(picture)
                    .children(self.panel(cx).filter(|_| !empty)),
            )
    }
}
