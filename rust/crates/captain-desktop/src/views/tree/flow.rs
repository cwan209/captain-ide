//! Where the cards and lines of the tree go, in content pixels around the middle of the picture;
//! [`super::camera`] puts that on screen.
//!
//! The shape is who belongs to whom: the main task at the left, its subtasks in a column beside
//! it, the subtasks of an opened one in the next column. In a narrow window ([`Flow::Down`]) they
//! stand below each other instead, each level further in. Who waits for whom is the order in the
//! column and a second line between two tasks, also of different parts.

use super::items::Item;
use super::shape::{Flow, Rect};
use crate::store::order;

pub const CARD_W: f32 = 300.;
/// Beside a plan, in half a window: a third level has to fit there (Luke 12/25).
pub const CARD_SLIM: f32 = 190.;
/// With room for two lines of title, and for one.
pub const CARD_H: f32 = 90.;
pub const CARD_LOW: f32 = 60.;
/// More rows than this get low cards, so that all of them still fit at a readable size.
const ROWS: usize = 8;
/// Between two rows, with room for an arrow.
const APART: f32 = 28.;
const APART_LOW: f32 = 18.;
/// Between two columns: the lines fan out here, and waits run around cards.
const GAP: f32 = 96.;
const GAP_SLIM: f32 = 56.;
/// How much further in the next level stands in a narrow window.
const INDENT: f32 = 44.;
/// How far a wait that passes other cards runs beside them; each further one more, so that the eye
/// can follow one of two long ones.
const OUT: f32 = 20.;
const OUT_MORE: f32 = 16.;
const OUT_MOST: f32 = 60.;
/// Clear of the parts of a card it passes in a narrow window, and of their own waits.
const PAST: f32 = INDENT + 24.;

/// What a line says.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Tie {
    /// `from` is a part of `to`.
    Part,
    /// `to` waits for `from`, right below it with nothing between.
    Next,
    /// `to` waits for `from`, past other cards: this far beside them.
    Around(f32),
}

/// A line from one item to another, both by index, the way work goes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Line {
    pub from: usize,
    pub to: usize,
    pub tie: Tie,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Layout {
    /// One box per item, in the items' order.
    pub boxes: Vec<Rect>,
    pub lines: Vec<Line>,
    /// All of it.
    pub all: Rect,
}

/// Lays out `items` with who `waits` for whom among them ([`super::items::waits`]).
#[must_use]
pub fn layout(items: &[Item], waits: &[(usize, usize)], flow: Flow) -> Layout {
    laid_out(items, waits, flow, (CARD_W, GAP))
}

fn laid_out(
    items: &[Item],
    waits: &[(usize, usize)],
    flow: Flow,
    (wide, gap): (f32, f32),
) -> Layout {
    if items.is_empty() {
        return Layout::default();
    }
    let mut kids = vec![Vec::new(); items.len()];
    for (i, item) in items.iter().enumerate() {
        if let Some(p) = item.parent.filter(|&p| p < i) {
            kids[p].push(i);
        }
    }
    let waits = needed(waits);
    // A wait between tasks of two parts puts the parts in that order, too.
    let order: Vec<_> = (waits.iter())
        .filter_map(|w| side_by_side(items, *w))
        .collect();
    for k in &mut kids {
        *k = order::firsts_first(k, &order);
    }
    let rows = match flow {
        Flow::Across => kids.iter().filter(|k| k.is_empty()).count(),
        Flow::Down => items.len(),
    };
    let (high, apart) = if rows > ROWS {
        (CARD_LOW, APART_LOW)
    } else {
        (CARD_H, APART)
    };
    let mut plan = Plan {
        kids,
        flow,
        wide,
        gap,
        high,
        apart,
        boxes: vec![Rect::default(); items.len()],
    };
    plan.place(0, 0., 0.);
    let mut lines = plan.lines(&waits);
    for w in waits {
        if items[w.0].parent != items[w.1].parent {
            let line = plan.across(w, &lines);
            lines.push(line);
        }
    }
    let Plan { mut boxes, .. } = plan;
    let mut all = around(&boxes);
    for l in &lines {
        if let Tie::Around(out) = l.tie {
            let right = right(&boxes[l.from]).max(right(&boxes[l.to])) + out;
            all.w = all.w.max(right - all.x);
        }
    }
    let middle = all.middle();
    for r in boxes.iter_mut().chain([&mut all]) {
        r.x -= middle.0;
        r.y -= middle.1;
    }
    Layout { boxes, lines, all }
}

/// Beside a plan cards are never drawn smaller than this share of their size.
pub const AT_LEAST: f32 = 0.78;

/// How many columns of narrow cards show at once in a tree this wide beside a plan.
#[must_use]
pub fn columns(width: f32) -> usize {
    const SIDES: f32 = 40.;
    let columns = |n: &usize| {
        let n = f32::from(u8::try_from(*n).unwrap_or(u8::MAX));
        (n * (CARD_SLIM + GAP_SLIM) - GAP_SLIM) * AT_LEAST + SIDES <= width
    };
    (1..=12).take_while(columns).count()
}

/// The tree beside a plan: left to right as everywhere (Luke 12/25: "looking good"), with narrower
/// cards when it would not fit `width` at a glance. What still does not fit is moved to. Only where
/// not even two columns fit do the tasks stand below each other.
#[must_use]
pub fn beside(items: &[Item], waits: &[(usize, usize)], width: f32) -> (Flow, Layout) {
    let slim = |flow| (flow, laid_out(items, waits, flow, (CARD_SLIM, GAP_SLIM)));
    if columns(width) < 2 {
        return slim(Flow::Down);
    }
    let full = layout(items, waits, Flow::Across);
    if full.all.w * AT_LEAST <= width {
        return (Flow::Across, full);
    }
    slim(Flow::Across)
}

/// What holds all of `boxes`.
#[must_use]
pub fn around(boxes: &[Rect]) -> Rect {
    let mut all = boxes.first().copied().unwrap_or_default();
    for b in boxes {
        let (right, end) = (
            (all.x + all.w).max(b.x + b.w),
            (all.y + all.h).max(b.y + b.h),
        );
        (all.x, all.y) = (all.x.min(b.x), all.y.min(b.y));
        (all.w, all.h) = (right - all.x, end - all.y);
    }
    all
}

struct Plan {
    /// The parts of each item, in the order they are drawn.
    kids: Vec<Vec<usize>>,
    flow: Flow,
    wide: f32,
    gap: f32,
    high: f32,
    apart: f32,
    boxes: Vec<Rect>,
}

impl Plan {
    /// Places `i` and all under it from `top` down; returns where that ends.
    fn place(&mut self, i: usize, x: f32, top: f32) -> f32 {
        let mut card = Rect {
            x,
            y: top,
            w: self.wide,
            h: self.high,
        };
        let kids = self.kids[i].clone();
        let (beside, mut at) = match self.flow {
            Flow::Across => (x + self.wide + self.gap, top),
            Flow::Down => (x + INDENT, top + self.high + self.apart),
        };
        for k in &kids {
            at = self.place(*k, beside, at) + self.apart;
        }
        let mut end = top + self.high;
        if let (Some(a), Some(b)) = (kids.first(), kids.last()) {
            end = at - self.apart;
            if self.flow == Flow::Across {
                // Beside the middle of its parts.
                let (a, b) = (self.boxes[*a], self.boxes[*b]);
                card.y = f32::midpoint(a.y, b.y);
            }
        }
        self.boxes[i] = card;
        end
    }

    /// How many levels of parts are drawn under `i`.
    fn levels(&self, i: usize) -> usize {
        let kids = self.kids[i].iter();
        kids.map(|k| self.levels(*k) + 1).max().unwrap_or(0)
    }

    fn lines(&self, waits: &[(usize, usize)]) -> Vec<Line> {
        let mut out = Vec::new();
        for (to, kids) in self.kids.iter().enumerate() {
            out.extend(kids.iter().map(|&from| Line {
                from,
                to,
                tie: Tie::Part,
            }));
            // The rows each way beside the cards is taken for, and to whom.
            let mut ways: Vec<Vec<((usize, usize), usize)>> = Vec::new();
            for &(from, to) in waits {
                let at = |i: usize| kids.iter().position(|k| *k == i);
                let (Some(a), Some(b)) = (at(from), at(to)) else {
                    continue;
                };
                let free = self.flow == Flow::Across || self.kids[from].is_empty();
                let tie = if b == a + 1 && free {
                    Tie::Next
                } else {
                    let span = (a.min(b), a.max(b));
                    // Waits for the same task run together.
                    let clear = |w: &[((usize, usize), usize)]| {
                        let apart = |t: (usize, usize)| t.1 <= span.0 || span.1 <= t.0;
                        w.iter().all(|(t, of)| *of == to || apart(*t))
                    };
                    let same = |w: &Vec<_>| clear(w) && w.iter().any(|(_, of)| *of == to);
                    let way = (ways.iter().position(same))
                        .or_else(|| ways.iter().position(|w| clear(w)))
                        .unwrap_or_else(|| {
                            ways.push(Vec::new());
                            ways.len() - 1
                        });
                    ways[way].push((span, to));
                    #[allow(clippy::cast_precision_loss)] // a handful.
                    let out = (OUT + OUT_MORE * way as f32).min(OUT_MOST);
                    // In a narrow window the parts of those it passes stick out.
                    let past = kids[span.0..span.1].iter().map(|k| self.levels(*k));
                    Tie::Around(match self.flow {
                        Flow::Across => out,
                        #[allow(clippy::cast_precision_loss)]
                        Flow::Down => out + PAST * past.max().unwrap_or(0) as f32,
                    })
                };
                out.push(Line { from, to, tie });
            }
        }
        out
    }

    /// The line of a wait between tasks of two parts: straight down where the one stands right
    /// below the other, else beside everything between them, clear of the `lines` there already.
    fn across(&self, (from, to): (usize, usize), lines: &[Line]) -> Line {
        let (first, then) = (self.boxes[from], self.boxes[to]);
        let below = then.y - (first.y + first.h);
        if (first.x - then.x).abs() < 1. && below > 0. && below < self.apart + 1. {
            return Line {
                from,
                to,
                tie: Tie::Next,
            };
        }
        let span = |a: &Rect, b: &Rect| (a.y.min(b.y), (a.y + a.h).max(b.y + b.h));
        let (top, end) = span(&first, &then);
        let between = |r: &&Rect| r.y < end && top < r.y + r.h;
        let edge = right(&first).max(right(&then));
        let most = (self.boxes.iter().filter(between).map(right)).fold(edge, f32::max);
        let taken: Vec<f32> = (lines.iter().filter(|l| l.to != to))
            .filter_map(|l| {
                let Tie::Around(out) = l.tie else {
                    return None;
                };
                let (from, to) = (&self.boxes[l.from], &self.boxes[l.to]);
                let (start, stop) = span(from, to);
                (start < end && top < stop).then(|| right(from).max(right(to)) + out)
            })
            .collect();
        let mut x = most + OUT;
        while x < most + OUT_MOST && taken.iter().any(|t| (t - x).abs() < OUT_MORE / 2.) {
            x += OUT_MORE;
        }
        Line {
            from,
            to,
            tie: Tie::Around(x - edge),
        }
    }
}

fn right(r: &Rect) -> f32 {
    r.x + r.w
}

/// The two that `wait` puts in order: its own tasks, or what they are inside of under the task that
/// holds both.
fn side_by_side(items: &[Item], wait: (usize, usize)) -> Option<(usize, usize)> {
    let line = |mut i: usize| {
        let mut out = vec![i];
        while let Some(p) = items[i].parent.filter(|&p| p < i) {
            out.push(p);
            i = p;
        }
        out.reverse();
        out
    };
    let (a, b) = (line(wait.0), line(wait.1));
    a.into_iter().zip(b).find(|(x, y)| x != y)
}

/// `waits` without those that follow from others: a before b before c already says a before c.
fn needed(waits: &[(usize, usize)]) -> Vec<(usize, usize)> {
    let follows = |(from, to): (usize, usize)| {
        let mut seen = vec![from];
        let mut next = 0;
        while let Some(&i) = seen.get(next) {
            next += 1;
            for &(_, b) in waits.iter().filter(|w| w.0 == i && **w != (from, to)) {
                if b == to {
                    return true;
                }
                if !seen.contains(&b) {
                    seen.push(b);
                }
            }
        }
        false
    };
    waits.iter().copied().filter(|w| !follows(*w)).collect()
}

#[cfg(test)]
#[path = "flow_tests.rs"]
mod tests;
