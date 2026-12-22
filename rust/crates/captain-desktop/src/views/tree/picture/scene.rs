//! One frame of the picture: where the boxes and the camera are right now on their way to where
//! they belong, the lines between them, and the dots on the lines.

use std::collections::HashSet;
use std::rc::Rc;

use gpui_kit::prelude::*;
use gpui_kit::{
    Animation, AnimationExt as _, AnyElement, App, Context, Hsla, MouseButton, PathBuilder,
    SharedString, TestSupportExt as _, Window, canvas, div, point, px,
};

use super::{Picture, RUN, TreeView};
use crate::ui::motion;
use crate::ui::tone::Tone;
use crate::views::status::Status;
use crate::views::tree::camera::View;
use crate::views::tree::flow::Line;
use crate::views::tree::lines::{Curve, Ends, along, curves};
use crate::views::tree::shape::{Flow, Rect};

/// Past this many boxes they go straight to their places: each one that travels is worked out
/// again every frame.
const TRAVELLERS: usize = 200;
const DOT: f32 = 10.;

/// A line as painted, in the picture's screen pixels.
struct Stroke {
    curves: Vec<Curve>,
    colour: Hsla,
    width: f32,
}

impl TreeView {
    pub(super) fn draw(
        &mut self,
        p: &Rc<Picture>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let view = self.now(window, cx);
        let (boxes, seen) = self.boxes_now(p, window, cx);
        let area = self.area.get();
        let visible = Rect {
            x: 0.,
            y: 0.,
            ..area
        };
        let near = self.near(p);
        let dim = |i: usize| !near.is_empty() && !near.contains(&i);
        let down = if p.flow == Flow::Down { 1000. } else { 0. };
        let down = (motion::glide("tree-turn", down, window, cx) / 1000.).clamp(0., 1.);

        let mut strokes = Vec::new();
        let mut dots = Vec::new();
        for l in &p.layout.lines {
            let run = on_screen(p, l, &boxes, &view, down);
            for d in self.dots.iter().filter(|d| d.from == p.items[l.from].id) {
                dots.push(dot(d.key, l.to, run.clone(), view.scale, cx));
            }
            if !bounds(&run).meets(&visible) {
                continue;
            }
            let (hot, faint) = (
                near.contains(&l.from) && near.contains(&l.to),
                dim(l.from) || dim(l.to),
            );
            let colour = if hot {
                Tone::Text.hsla(cx)
            } else if through(p, l) {
                Tone::Success.hsla(cx).opacity(0.7)
            } else {
                Tone::Text.hsla(cx).opacity(0.26)
            };
            strokes.push(Stroke {
                curves: run,
                colour: if faint && !hot {
                    colour.opacity(0.3)
                } else {
                    colour
                },
                width: if hot { 2.2 } else { 1.5 } * view.scale.max(0.6),
            });
        }
        let (mut frames, mut cards) = (Vec::new(), Vec::new());
        for (i, item) in p.items.iter().enumerate() {
            let r = view.on_screen(boxes[i]);
            if !r.meets(&visible) && area.w > 0. {
                continue;
            }
            // A task inside what the pointer is on belongs to it.
            let faint = dim(i) && !(item.open && holds(p, i, &near));
            let look = Look {
                r,
                scale: view.scale,
                faint,
                seen: seen[i],
            };
            if item.open {
                frames.push(self.frame(item, &look, cx));
            } else {
                cards.push(self.card(item, &look, cx));
            }
        }
        self.drawn = p
            .items
            .iter()
            .zip(&boxes)
            .map(|(item, r)| (item.id.clone(), *r))
            .collect();
        div()
            .id("tree-canvas")
            .test_support()
            .absolute()
            .size_full()
            .overflow_hidden()
            .on_scroll(cx.listener(Self::wheel))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::drag_start))
            .on_mouse_move(cx.listener(Self::drag_move))
            .on_click(cx.listener(Self::click_beside))
            .children(frames)
            .child(self.lines(strokes, cx))
            .children(cards)
            .children(dots)
    }

    /// The camera on its way. A move of the pointer's own shows at once.
    fn now(&mut self, window: &mut Window, cx: &mut App) -> View {
        let scene = self.scene();
        let to = self.camera.view(&scene);
        let direct = std::mem::take(&mut self.direct) || self.drawn.is_empty();
        let mut go = |id: &'static str, to: f32| {
            if direct {
                motion::place(id, to, window, cx)
            } else {
                motion::glide(id, to, window, cx)
            }
        };
        View {
            x: go("tree-camera-x", to.x),
            y: go("tree-camera-y", to.y),
            // A spring settles within a tenth, far too coarse for a scale.
            scale: go("tree-camera-scale", to.scale * 1000.) / 1000.,
        }
    }

    /// Where every box is now, and how much it shows: a new one comes out of the task it is under.
    fn boxes_now(&self, p: &Picture, window: &mut Window, cx: &mut App) -> (Vec<Rect>, Vec<f32>) {
        let all = &p.layout.boxes;
        if all.len() > TRAVELLERS || self.drawn.is_empty() {
            return (all.clone(), vec![1.; all.len()]);
        }
        let mut now = Vec::with_capacity(all.len());
        let mut seen = Vec::with_capacity(all.len());
        for (item, to) in p.items.iter().zip(all) {
            let id = |of: &str| SharedString::from(format!("tree-{of}-{}", item.id));
            let above = item.parent.and_then(|i| self.drawn.get(&p.items[i].id));
            if !self.drawn.contains_key(&item.id)
                && let Some(from) = above
            {
                let (x, y) = from.middle();
                motion::place(id("x"), x - to.w / 2., window, cx);
                motion::place(id("y"), y - to.h / 2., window, cx);
                motion::place(id("seen"), 0., window, cx);
            }
            now.push(Rect {
                x: motion::glide(id("x"), to.x, window, cx),
                y: motion::glide(id("y"), to.y, window, cx),
                w: motion::glide(id("w"), to.w, window, cx).max(1.),
                h: motion::glide(id("h"), to.h, window, cx).max(1.),
            });
            seen.push(motion::fill(id("seen"), 1., window, cx));
        }
        (now, seen)
    }

    /// The task under the pointer with everything before and after it; empty with no pointer.
    fn near(&self, p: &Picture) -> HashSet<usize> {
        let mut near = HashSet::new();
        let at = self
            .hover
            .as_deref()
            .and_then(|id| p.items.iter().position(|x| x.id == id));
        let Some(at) = at else { return near };
        for back in [true, false] {
            let mut stack = vec![at];
            let mut seen = HashSet::new();
            while let Some(i) = stack.pop() {
                if !seen.insert(i) {
                    continue;
                }
                for l in &p.layout.lines {
                    let (here, next) = if back { (l.to, l.from) } else { (l.from, l.to) };
                    if here == i {
                        stack.push(next);
                    }
                }
            }
            near.extend(seen);
        }
        near
    }

    fn lines(&self, strokes: Vec<Stroke>, cx: &Context<Self>) -> impl IntoElement + use<> {
        let area = Rc::clone(&self.area);
        let me = cx.weak_entity();
        canvas(
            move |b, _, cx| {
                let now = Rect {
                    x: b.origin.x.into(),
                    y: b.origin.y.into(),
                    w: b.size.width.into(),
                    h: b.size.height.into(),
                };
                let was = area.replace(now);
                // Drawn for another size: once more, for this one.
                if (was.w, was.h) != (now.w, now.h) {
                    cx.defer(move |cx| {
                        let _ = me.update(cx, |this, cx| {
                            this.direct = true;
                            cx.notify();
                        });
                    });
                }
            },
            move |b, (), window, _| {
                for s in &strokes {
                    let at = |(x, y): (f32, f32)| b.origin + point(px(x), px(y));
                    let mut path = PathBuilder::stroke(px(s.width));
                    if let Some(first) = s.curves.first() {
                        path.move_to(at(first[0]));
                    }
                    for [_, a, b, to] in &s.curves {
                        path.cubic_bezier_to(at(*to), at(*a), at(*b));
                    }
                    if let Ok(path) = path.build() {
                        window.paint_path(path, s.colour);
                    }
                }
            },
        )
        .absolute()
        .size_full()
    }
}

/// How one box is drawn in this frame.
pub(super) struct Look {
    pub r: Rect,
    pub scale: f32,
    /// Not on the way to or from the task under the pointer.
    pub faint: bool,
    /// 0 to 1 while it appears.
    pub seen: f32,
}

impl Look {
    pub fn opacity(&self) -> f32 {
        self.seen * if self.faint { 0.4 } else { 1. }
    }

    /// Text and room at the camera's scale. Half pixels only: GPUI keeps every size of a letter
    /// it ever drew.
    pub fn text(&self, size: f32) -> gpui_kit::Pixels {
        px(((size * self.scale * 2.).round() / 2.).max(1.))
    }
}

/// `l` between where its ends are now. Its lanes stand where they belong already: nobody sees them.
fn on_screen(p: &Picture, l: &Line, boxes: &[Rect], view: &View, down: f32) -> Vec<Curve> {
    let ends = if p.items[l.to].parent == Some(l.from) {
        Ends::Into
    } else if p.items[l.from].parent == Some(l.to) && p.items[l.to].parent.is_some() {
        Ends::OutOf
    } else {
        Ends::Beside
    };
    let mut run = curves(boxes[l.from], &l.lanes, boxes[l.to], ends, down);
    for at in run.iter_mut().flatten() {
        *at = (at.0 * view.scale + view.x, at.1 * view.scale + view.y);
    }
    run
}

/// Work has come through this line: its task is done, or for a line into a frame, everything the
/// frame waited for.
fn through(p: &Picture, l: &Line) -> bool {
    let done = |i: usize| p.items[i].status == Status::Done;
    if p.items[l.to].parent == Some(l.from) {
        let mut before = p.layout.lines.iter().filter(|x| x.to == l.from);
        before.all(|x| p.items[x.from].parent == Some(l.from) || done(x.from))
    } else {
        done(l.from)
    }
}

/// Something in `near` is inside the frame `i`.
fn holds(p: &Picture, i: usize, near: &HashSet<usize>) -> bool {
    near.iter().any(|&n| {
        let mut at = p.items[n].parent;
        while let Some(a) = at {
            if a == i {
                return true;
            }
            at = p.items[a].parent;
        }
        false
    })
}

fn bounds(run: &[Curve]) -> Rect {
    let (mut a, mut b) = ((f32::MAX, f32::MAX), (f32::MIN, f32::MIN));
    for q in run.iter().flatten() {
        a = (a.0.min(q.0), a.1.min(q.1));
        b = (b.0.max(q.0), b.1.max(q.1));
    }
    // A straight line has no height, and would meet nothing.
    Rect {
        x: a.0,
        y: a.1,
        w: (b.0 - a.0).max(1.),
        h: (b.1 - a.1).max(1.),
    }
}

/// The dot that runs once from a finished task along `run`.
fn dot(key: usize, to: usize, run: Vec<Curve>, scale: f32, cx: &App) -> AnyElement {
    let size = DOT * scale.max(0.6);
    div()
        .id("tree-dot")
        .test_support()
        .absolute()
        .size(px(size))
        .rounded_full()
        .bg(Tone::Success.hsla(cx))
        .with_animation(
            SharedString::from(format!("tree-dot-{key}-{to}")),
            Animation::new(RUN).with_easing(|t| t * t * (3. - 2. * t)),
            move |e, t| {
                let (x, y) = along(&run, t).unwrap_or_default();
                e.left(px(x - size / 2.))
                    .top(px(y - size / 2.))
                    .opacity(if t >= 1. { 0. } else { 1. })
            },
        )
        .into_any_element()
}
