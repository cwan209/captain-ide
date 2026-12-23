//! The sidebar's task rows, each placed by its own height: a main task has up to two lines of
//! title and a bar with one part per subtask, a subtask one line. Opening a tree moves the edge
//! its rows come out from under, and the pill under the chosen row slides from the last one.

use std::rc::Rc;
use std::time::Duration;

use gpui_kit::component::{Icon, IconName, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, FontWeight, Hsla, MouseButton, SharedString, TestSupportExt as _, TextRun,
    Window, div, point, px, radians,
};

use super::super::rollup::Rollup;
use super::super::rows::{Line, Row};
use super::{Sidebar, TASKS, sized, text_scale};
use crate::app::nav;
use crate::app::routes::Route;
use crate::store::model::{Data, Node};
use crate::t;
use crate::ui::menu::MenuExt;
use crate::ui::tone::Tone;
use crate::ui::{motion, parts, progress};
use crate::views::sidebar::menu;
use crate::views::status_mark::{StatusMark, steps};
use crate::views::task::menu::Item;
use crate::views::task::rows;

const SLIDE: Duration = Duration::from_millis(320);
const TITLE: f32 = 14.;
const META: f32 = 12.;
const LINE: f32 = 22.;
/// Left and right of a row, and between its parts.
const SIDE: f32 = 10.;
const GAP: f32 = 9.;
const MARK: f32 = 14.;
const TRIANGLE: f32 = 18.;
const BAR: f32 = 4.;
/// A subtask's row, and what a main task's has around its title: over it, under it, and over and
/// under its bar.
const SUBTASK: f32 = 32.;
const MAIN_PAD: f32 = 8.;
const BAR_PAD: f32 = 7.;
/// Deeper subtasks stay at this indent, or their titles have no room left.
const DEEPEST: u8 = 6;

/// Where a row is: in the list, or, for the pill, in the sidebar.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Place {
    y: f32,
    height: f32,
}

impl Place {
    pub(super) const fn new(y: f32, height: f32) -> Self {
        Self { y, height }
    }

    /// The least scrolling from `top` that shows all of it in a list `view` high.
    fn in_view(self, top: f32, view: f32) -> f32 {
        top.max(self.y + self.height - view).min(self.y)
    }

    /// Where the part of it that shows is in the sidebar, with the list scrolled by `top`: the
    /// pill is drawn outside the list, so nothing else keeps it out from behind the heading.
    fn under_heading(self, top: f32) -> Self {
        let y = (self.y - top).max(0.);
        let end = (self.y + self.height - top).max(0.);
        Self::new(TASKS + y, end - y)
    }

    fn towards(self, to: Self, t: f32) -> Self {
        let mix = |a: f32, b: f32| a + (b - a) * t;
        Self::new(mix(self.y, to.y), mix(self.height, to.height))
    }
}

/// The grey under the chosen row. It keeps to its row while trees open and close around it, and
/// slides only when another one is chosen.
#[derive(Debug, Default)]
pub(super) struct Pill {
    /// The chosen row, and where the pill was when that was chosen.
    on: Option<(String, Place)>,
    drawn: Option<Place>,
}

impl Pill {
    pub(super) fn draw(
        &mut self,
        chosen: Option<(String, Place)>,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<AnyElement> {
        let Some((key, place)) = chosen else {
            *self = Self::default();
            return None;
        };
        let from = match self.on.take() {
            Some((was, from)) if was == key => from,
            _ => self.drawn.unwrap_or(place),
        };
        let t = motion::once("sidebar-pill", &key, SLIDE, window, cx);
        let at = from.towards(place, t);
        self.on = Some((key, from));
        self.drawn = Some(at);
        Some(
            div()
                .id("sidebar-pill")
                .test_support()
                .absolute()
                .left_0()
                .w_full()
                .top(sized(at.y))
                .h(sized(at.height))
                .rounded_md()
                .bg(Tone::Selected.hsla(cx))
                .into_any_element(),
        )
    }
}

pub(super) struct Tasks {
    /// The rows in view.
    pub(super) rows: Vec<AnyElement>,
    pub(super) height: f32,
    /// Where in the sidebar the row of the task on the page is, or of the closest one above it
    /// while that is folded away.
    pub(super) chosen: Option<(String, Place)>,
}

/// A row to draw, by id: it is made after the store was read.
struct Shown {
    id: String,
    depth: usize,
    has_children: bool,
    open: bool,
    place: Place,
    /// How much of its height is out from under a moving edge.
    visible: f32,
}

impl Sidebar {
    /// The task list. Only the rows in view are made: with hundreds of tasks the others took most
    /// of every key press (12/22).
    pub(super) fn tasks(
        &mut self,
        route: &Route,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Tasks {
        self.open_trees(window, cx);
        let d = self.store.read(cx).data();
        let scale = text_scale(window);
        let width = f32::from(self.room.width) / scale;
        let lines = self.rows.lines(
            d,
            &mut |r| self.height(d, r, width, window),
            &mut |id, open| {
                let now = self.shares.get(id).copied();
                now.unwrap_or(if open { 1. } else { 0. })
            },
        );
        let height = lines.last().map_or(LINE, Line::bottom);
        let mut up = match route {
            Route::Task { id, .. } => Some(id.as_str()),
            _ => None,
        };
        let mut chosen = None;
        while let Some(id) = up {
            if let Some(l) = lines.iter().find(|l| l.row.node.id == id) {
                chosen = Some((format!("task-{id}"), Place::new(l.y, l.shown)));
                break;
            }
            up = d.node(id).and_then(|n| n.parent_id.as_deref());
        }
        // The list may have become shorter than it is scrolled; GPUI sees to that after this.
        let view = f32::from(self.room.height) / scale;
        let mut top = -f32::from(self.scroll.offset().y) / scale;
        if self.reveal {
            if let Some((_, row)) = &chosen {
                top = row.in_view(top, view);
                let x = self.scroll.offset().x;
                self.scroll.set_offset(point(x, px(-top * scale)));
            }
            // Trees that open or shut still move the row.
            self.reveal = self.shares.values().any(|s| *s > 0. && *s < 1.);
        }
        let top = top.min(height - view).max(0.);
        let shown: Vec<Shown> = (lines.iter())
            .filter(|l| l.bottom() > top && l.y < top + view)
            .map(|l| Shown {
                id: l.row.node.id.clone(),
                depth: l.row.depth,
                has_children: l.row.has_children,
                open: l.row.open,
                place: Place::new(l.y, l.height),
                visible: l.shown,
            })
            .collect();
        let rows = if lines.is_empty() {
            let none = div()
                .px(sized(SIDE))
                .text_sm()
                .text_color(Tone::Muted.hsla(cx))
                .child(t!("还没有任务", "No tasks yet"));
            vec![none.into_any_element()]
        } else {
            let below = Rollup::new(d);
            let row = |r: &Shown| self.task_row(r, &below, width, window, cx);
            shown.iter().filter_map(row).collect()
        };
        Tasks {
            rows,
            height,
            chosen: chosen.map(|(key, row)| (key, row.under_heading(top))),
        }
    }

    /// Moves every tree on screen towards open or shut. One that shuts keeps its rows until it is.
    fn open_trees(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut trees = Vec::new();
        let d = self.store.read(cx).data();
        self.rows.lines(d, &mut |_| 0., &mut |id, open| {
            trees.push((id.to_owned(), open));
            let out = open || self.shares.get(id).is_some_and(|s| *s > 0.);
            if out { 1. } else { 0. }
        });
        self.shares = (trees.into_iter())
            .map(|(id, open)| {
                let at = SharedString::from(format!("open-{id}"));
                let share = motion::fill(at, if open { 1. } else { 0. }, window, cx);
                (id, share)
            })
            .collect();
    }

    fn height(&self, d: &Data, r: &Row, width: f32, window: &Window) -> f32 {
        if r.depth > 0 {
            return SUBTASK;
        }
        MAIN_PAD + self.title_lines(d, r, width, window) * LINE + bar(r.has_children) + MAIN_PAD
    }

    /// One or two. The cost under the pointer is left out: a row must not grow when pointed at.
    fn title_lines(&self, d: &Data, r: &Row, width: f32, window: &Window) -> f32 {
        let mut room = width - 2. * SIDE - MARK - GAP;
        if self.unseen.is_new(&r.node.id) {
            // Its text, its padding and its border.
            room -= measure(just_done(), META, FontWeight::NORMAL, window) + 10. + GAP;
        } else {
            let meta = rows::meta(d, r.node, false).join(" · ");
            if !meta.is_empty() {
                room -= measure(&meta, META, FontWeight::NORMAL, window) + GAP;
            }
        }
        if r.has_children {
            room -= TRIANGLE + GAP;
        }
        let title = measure(&r.node.title, TITLE, FontWeight::MEDIUM, window);
        if title > room - 1. { 2. } else { 1. }
    }

    /// The pointer never costs a row letters of its name (12/23: 「订单服务失…」, and at large text
    /// one letter): the cost shows only beside a name that keeps its one line whole.
    fn cost_fits(d: &Data, n: &Node, row: &Shown, width: f32, window: &Window) -> bool {
        let mut room = width - indent(row.depth) - SIDE - MARK - GAP;
        if row.has_children {
            room -= TRIANGLE + GAP;
        }
        let meta = rows::meta(d, n, true).join(" · ");
        room -= measure(&meta, META, FontWeight::NORMAL, window) + GAP;
        let weight = if n.parent_id.is_none() {
            FontWeight::MEDIUM
        } else {
            FontWeight::NORMAL
        };
        measure(&n.title, TITLE, weight, window) <= room - 1.
    }

    fn task_row(
        &self,
        row: &Shown,
        below: &Rollup,
        width: f32,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let scale = text_scale(window);
        let d = self.store.read(cx).data();
        let n = d.node(&row.id)?;
        let id = n.id.clone();
        let status = below.status(d, n);
        let main = row.depth == 0;
        let open_id = id.clone();
        let cost = self.hovered.as_deref() == Some(id.as_str())
            && Self::cost_fits(d, n, row, width, window);
        let just_finished = self.unseen.is_new(&id);
        let two = main && row.place.height - bar(row.has_children) > 2. * MAIN_PAD + 1.5 * LINE;
        let head = h_flex()
            .items_start()
            .gap(sized(GAP))
            .child(
                div().mt(sized((LINE - MARK) / 2.)).child(
                    StatusMark::new(SharedString::from(format!("mark-{id}")), status)
                        .size(px(MARK * scale)),
                ),
            )
            .child(self.title(n, two))
            // Instead of the count, which says no more once all is done: both left the title a few
            // letters.
            .when(just_finished, |h| {
                h.child(
                    div()
                        .id(SharedString::from(format!("just-done-{id}")))
                        .test_support()
                        .flex_none()
                        .text_size(sized(META))
                        .px_1()
                        .rounded_sm()
                        .border_1()
                        .border_color(Tone::Border.hsla(cx))
                        .text_color(Tone::Muted.hsla(cx))
                        .child(just_done()),
                )
            })
            .when(!just_finished, |h| h.children(Self::meta(d, n, cost, cx)))
            .when(row.has_children, |h| {
                h.child(self.triangle(&id, row.open, cx))
            });
        let line = div()
            .id(SharedString::from(format!("task-{id}")))
            .test_support()
            .aria_label(SharedString::from(format!(
                "{} · {}",
                n.title,
                status.label()
            )))
            .w_full()
            .h(sized(row.place.height))
            .pl(sized(indent(row.depth)))
            .pr(sized(SIDE))
            .pt(sized(if main {
                MAIN_PAD
            } else {
                (SUBTASK - LINE) / 2.
            }))
            .rounded_md()
            .cursor_pointer()
            .text_size(sized(TITLE))
            .line_height(sized(LINE))
            .hover(|s| s.bg(Tone::Selected.hsla(cx).opacity(0.5)))
            .on_click(cx.listener(move |this, _, _, cx| {
                let to = Route::opening(this.store.read(cx).data(), &open_id);
                nav::go(to, cx);
            }))
            .child(head)
            .when(main && row.has_children, |l| {
                let bar = SharedString::from(format!("bar-{id}"));
                l.child(
                    div()
                        .pt(sized(BAR_PAD))
                        .pl(sized(MARK + GAP))
                        .child(progress::segments(bar, steps(d, &id), px(BAR * scale))),
                )
            });
        let line = self.with_menu(&id, Self::pointed(&id, line, cx), cx);
        Some(
            div()
                .absolute()
                .left_0()
                .w_full()
                .top(sized(row.place.y))
                .h(sized(row.visible))
                .overflow_hidden()
                .child(line)
                .into_any_element(),
        )
    }

    fn title(&self, n: &Node, two_lines: bool) -> impl IntoElement + use<> {
        div()
            .id(SharedString::from(format!("title-{}", n.id)))
            .test_support()
            .flex_1()
            .min_w_0()
            .map(|t| {
                if two_lines {
                    t.whitespace_normal().line_clamp(2).text_ellipsis()
                } else {
                    t.truncate()
                }
            })
            .when(n.parent_id.is_none(), |t| t.font_weight(FontWeight::MEDIUM))
            .when(self.pressed.as_deref() != Some(n.id.as_str()), |t| {
                t.tooltip(parts::whole(n.title.clone()))
            })
            .child(n.title.clone())
    }

    /// What the task page's own tree list used to show after a title (Luke 12/21: one tree, here).
    fn meta(d: &Data, n: &Node, hovered: bool, cx: &App) -> Option<AnyElement> {
        let meta = rows::meta(d, n, hovered);
        (!meta.is_empty()).then(|| {
            let text = meta.join(" · ");
            div()
                .id(SharedString::from(format!("task-meta-{}", n.id)))
                .test_support()
                .aria_label(SharedString::from(text.clone()))
                .flex_none()
                .text_size(sized(META))
                .text_color(Tone::Muted.hsla(cx))
                .child(text)
                .into_any_element()
        })
    }

    /// The disclosure triangle: folds the task's tree without leaving the page. It turns as the
    /// tree opens.
    fn triangle(&self, id: &str, open: bool, cx: &Context<Self>) -> impl IntoElement + use<> {
        let fold_id = id.to_owned();
        let turned = self.shares.get(id).copied().unwrap_or(0.);
        h_flex()
            .id(SharedString::from(format!("fold-{id}")))
            .test_support()
            .aria_label(if open {
                t!("收起", "Collapse")
            } else {
                t!("展开", "Expand")
            })
            .flex_none()
            .justify_center()
            .w(sized(TRIANGLE))
            .h(sized(LINE))
            .rounded_sm()
            .text_color(Tone::Muted.hsla(cx))
            .hover(|s| s.text_color(Tone::Text.hsla(cx)))
            .child(
                Icon::new(IconName::ChevronRight)
                    .size(sized(12.))
                    .rotate(radians(turned * std::f32::consts::FRAC_PI_2)),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                let store = this.store.read(cx);
                this.rows.toggle(store.data(), &fold_id);
                cx.notify();
            }))
    }

    /// The row under the pointer shows its cost, and a right click hides its name's tooltip until
    /// the pointer comes back.
    fn pointed<E>(id: &str, line: E, cx: &Context<Self>) -> E
    where
        E: StatefulInteractiveElement,
    {
        let (pressed, over_id) = (id.to_owned(), id.to_owned());
        line.on_mouse_down(
            MouseButton::Right,
            cx.listener(move |this, _, _, cx| {
                this.pressed = Some(pressed.clone());
                cx.notify();
            }),
        )
        .on_hover(cx.listener(move |this, over: &bool, _, cx| {
            if *over {
                this.pressed = None;
                this.hovered = Some(over_id.clone());
            } else if this.hovered.as_deref() == Some(over_id.as_str()) {
                this.hovered = None;
            }
            cx.notify();
        }))
    }

    fn with_menu<E>(&self, id: &str, line: E, cx: &Context<Self>) -> impl IntoElement + use<E>
    where
        E: MenuExt + Element,
    {
        let this = cx.entity().downgrade();
        let about = id.to_owned();
        let say: menu::Say = Rc::new(move |text, failed, cx| {
            let _ = this.update(cx, |s, cx| s.say(&about, text, failed, cx));
        });
        let (store, menu_id) = (self.store.clone(), id.to_owned());
        line.captain_menu_with(
            menu::of(&self.store, id),
            Rc::new(move |picked, window, cx| {
                if let Some(item) = Item::from_id(picked) {
                    menu::pick(&say, &store, &menu_id, item, window, cx);
                }
            }),
        )
    }
}

/// What the bar of a main task with subtasks adds to its row.
fn bar(has_children: bool) -> f32 {
    if has_children { BAR_PAD + BAR } else { 0. }
}

fn just_done() -> &'static str {
    t!("刚完成", "Just done")
}

fn indent(depth: usize) -> f32 {
    let deep = u8::try_from(depth).unwrap_or(DEEPEST).min(DEEPEST);
    if deep == 0 {
        SIDE
    } else {
        32. + 16. * f32::from(deep - 1)
    }
}

/// How wide `text` is on one line at the normal text size. GPUI remembers
/// what it laid out in the last frame.
fn measure(text: &str, size: f32, weight: FontWeight, window: &Window) -> f32 {
    let mut font = window.text_style().font();
    font.weight = weight;
    // A title may hold a line break, which one line of text may not.
    let text = text.replace(['\n', '\r'], " ");
    let run = TextRun {
        len: text.len(),
        font,
        color: Hsla::default(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let line = window
        .text_system()
        .shape_line(text.into(), px(size), &[run], None);
    f32::from(line.width).ceil()
}
