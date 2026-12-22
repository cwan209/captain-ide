//! Where the cards, frames and lines of the tree go, in content pixels around the middle of the
//! picture; [`super::camera`] puts that on screen.
//!
//! The parts of a task stand in columns: what waits for nothing first, each other one as late as
//! what waits for it allows, the main task last. An opened task is a frame with its own parts laid
//! out the same way inside. In a narrow window ([`Flow::Down`]) columns become rows and the main
//! task is at the bottom.

use super::items::Item;
use super::shape::{Flow, HEAD, Rect};

pub const CARD_W: f32 = 188.;
pub const CARD_H: f32 = 98.;
/// Inside a frame, on the sides without its title.
const PAD: f32 = 16.;
/// Top to bottom, lines come in under the title and need room to bend there.
const INTO_DOWN: f32 = 24.;
/// Between two parts of the same column, and of the same row in a narrow window.
const APART: f32 = 26.;
const APART_DOWN: f32 = 18.;
/// How wide the way is that a line gets through a column it crosses.
const LANE: f32 = 14.;
/// Between columns inside a frame, and between rows.
const GAP_INSIDE: f32 = 44.;
const GAP_DOWN: f32 = 34.;
/// Between columns of the main task: as the window allows, within these.
const GAP: (f32, f32) = (38., 84.);

/// A line from one item to another, both by index, through the lanes left for it.
#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub from: usize,
    pub to: usize,
    pub lanes: Vec<Rect>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Layout {
    /// One box per item, in the items' order.
    pub boxes: Vec<Rect>,
    pub lines: Vec<Line>,
    /// All of it.
    pub all: Rect,
}

/// Lays out `items` with who `waits` for whom among them ([`super::items::waits`]) for a window
/// `width` wide.
#[must_use]
pub fn layout(items: &[Item], waits: &[(usize, usize)], flow: Flow, width: f32) -> Layout {
    if items.is_empty() {
        return Layout::default();
    }
    let mut kids = vec![Vec::new(); items.len()];
    for (i, item) in items.iter().enumerate() {
        if let Some(p) = item.parent.filter(|&p| p < i) {
            kids[p].push(i);
        }
    }
    let plan = Plan {
        items,
        kids,
        waits,
        flow,
    };
    let gap = match flow {
        Flow::Down => GAP_DOWN,
        // Wide gaps where there is room, so that the lines can be followed.
        Flow::Across => {
            let tight = plan.level(0, 0.);
            #[allow(clippy::cast_precision_loss)] // a tree has few columns.
            let gaps = tight.columns.max(1) as f32;
            ((width - 72. - tight.size.0) / gaps).clamp(GAP.0, GAP.1)
        }
    };
    let level = plan.level(0, gap);
    let (w, h) = level.size;
    let at = |r: Rect| Rect {
        x: r.x - w / 2.,
        y: r.y - h / 2.,
        ..r
    };
    let mut boxes = vec![Rect::default(); items.len()];
    for (i, r) in level.boxes {
        boxes[i] = at(r);
    }
    let lines = level.lines.into_iter().map(|l| Line {
        lanes: l.lanes.into_iter().map(at).collect(),
        ..l
    });
    Layout {
        boxes,
        lines: lines.collect(),
        all: at(Rect { x: 0., y: 0., w, h }),
    }
}

struct Plan<'a> {
    items: &'a [Item],
    kids: Vec<Vec<usize>>,
    waits: &'a [(usize, usize)],
    flow: Flow,
}

/// One task's parts laid out, from (0, 0).
#[derive(Default)]
struct Level {
    boxes: Vec<(usize, Rect)>,
    lines: Vec<Line>,
    size: (f32, f32),
    columns: usize,
}

/// What stands in a column: a part, or the way of line `.0` through it.
#[derive(Clone, Copy, PartialEq)]
enum Slot {
    Part(usize),
    Lane(usize),
}

impl Plan<'_> {
    fn level(&self, id: usize, gap: f32) -> Level {
        let kids = &self.kids[id];
        let main = self.items[id].parent.is_none();
        let waits: Vec<(usize, usize)> = self
            .waits
            .iter()
            .copied()
            .filter(|(a, b)| kids.contains(a) && kids.contains(b))
            .collect();
        let (column, last) = columns(kids, &waits);
        let col = |i: usize| {
            kids.iter()
                .position(|k| *k == i)
                .map_or(last, |at| column[at])
        };

        let mut cols: Vec<Vec<Slot>> = vec![Vec::new(); last];
        for (k, c) in kids.iter().zip(&column) {
            cols[*c].push(Slot::Part(*k));
        }
        if main {
            cols.push(vec![Slot::Part(id)]);
        }
        // Each wait, and the last parts into the task they are parts of.
        let mut ends = waits.clone();
        let waited = |k: &usize| waits.iter().any(|(a, _)| a == k);
        ends.extend(kids.iter().filter(|k| !waited(k)).map(|k| (*k, id)));
        // A line past a column gets a way of its own there, or it would run behind other cards.
        for (n, (a, b)) in ends.iter().enumerate() {
            for slots in cols.iter_mut().take(col(*b)).skip(col(*a) + 1) {
                slots.push(Slot::Lane(n));
            }
        }
        untangle(&mut cols, &ends);

        let inner: Vec<(usize, Level)> = kids
            .iter()
            .filter(|k| self.items[**k].open)
            .map(|k| (*k, self.level(*k, GAP_INSIDE.min(self.inside()))))
            .collect();
        let mut out = self.place(&cols, inner, gap, ends.len());
        for (n, (from, to)) in ends.into_iter().enumerate() {
            let mut lanes = std::mem::take(&mut out.lanes[n]);
            lanes.splice(0..0, out.aside(from, true));
            lanes.extend(out.aside(to, false));
            out.level.lines.push(Line { from, to, lanes });
        }
        if !main {
            // Into the frame: from its edge to the parts that start.
            let first = |k: &&usize| !waits.iter().any(|(_, b)| b == *k);
            out.level
                .lines
                .extend(kids.iter().filter(first).map(|k| Line {
                    from: id,
                    to: *k,
                    lanes: Vec::new(),
                }));
        }
        out.level.columns = last;
        out.level
    }

    fn inside(&self) -> f32 {
        match self.flow {
            Flow::Across => GAP_INSIDE,
            Flow::Down => GAP_DOWN,
        }
    }

    fn place(
        &self,
        cols: &[Vec<Slot>],
        mut inner: Vec<(usize, Level)>,
        gap: f32,
        lines: usize,
    ) -> Placed {
        let across = self.flow == Flow::Across;
        let head = if across { HEAD } else { HEAD + INTO_DOWN };
        // (along the flow, across it)
        let turn = |(w, h): (f32, f32)| if across { (w, h) } else { (h, w) };
        let (apart, card) = if across {
            (APART, (CARD_W, CARD_H))
        } else {
            (APART_DOWN, (CARD_H, CARD_W))
        };
        let size = |s: Slot| match s {
            Slot::Lane(_) => (0., LANE),
            Slot::Part(i) => inner.iter().find(|(k, _)| *k == i).map_or(card, |(_, l)| {
                turn((l.size.0 + 2. * PAD, l.size.1 + PAD + head))
            }),
        };
        let long: Vec<f32> = cols
            .iter()
            .map(|c| c.iter().map(|s| size(*s).0).fold(card.0, f32::max))
            .collect();
        let tall = |c: &Vec<Slot>| c.iter().map(|s| size(*s).1 + apart).sum::<f32>() - apart;
        let widest = cols.iter().map(tall).fold(0., f32::max);
        let mut out = Placed {
            level: Level::default(),
            lanes: vec![Vec::new(); lines],
            asides: Vec::new(),
        };
        let rect = |along: f32, beside: f32, long: f32, wide: f32| {
            let ((x, y), (w, h)) = (turn((along, beside)), turn((long, wide)));
            Rect { x, y, w, h }
        };
        let mut along = 0.;
        let mut parts = Vec::new();
        for (c, len) in cols.iter().zip(&long) {
            let mut beside = (widest - tall(c)) / 2.;
            for s in c {
                let (long, wide) = size(*s);
                match s {
                    Slot::Lane(n) => out.lanes[*n].push(rect(along, beside, *len, wide)),
                    Slot::Part(i) => {
                        let free = (len - long) / 2.;
                        let start = along + free;
                        parts.push((*i, rect(start, beside, long, wide)));
                        if free > 0. {
                            let before = rect(along, beside, free, wide);
                            let after = rect(start + long, beside, free, wide);
                            out.asides.push((*i, [before, after]));
                        }
                    }
                }
                beside += wide + apart;
            }
            along += len + gap;
        }
        for (i, r) in parts {
            out.level.boxes.push((i, r));
            let Some(at) = inner.iter().position(|(k, _)| *k == i) else {
                continue;
            };
            let level = inner.swap_remove(at).1;
            let into = |b: Rect| Rect {
                x: b.x + r.x + PAD,
                y: b.y + r.y + head,
                ..b
            };
            out.level
                .boxes
                .extend(level.boxes.into_iter().map(|(k, b)| (k, into(b))));
            out.level
                .lines
                .extend(level.lines.into_iter().map(|l| Line {
                    lanes: l.lanes.into_iter().map(into).collect(),
                    ..l
                }));
        }
        out.level.size = turn(((along - gap).max(0.), widest.max(0.)));
        out
    }
}

struct Placed {
    level: Level,
    /// The lanes of each line, in the order it runs through them.
    lanes: Vec<Vec<Rect>>,
    /// The room before and after a part that is shorter than its column. Its lines go straight
    /// there, or they would bend behind the frame that makes the column long.
    asides: Vec<(usize, [Rect; 2])>,
}

impl Placed {
    fn aside(&self, part: usize, after: bool) -> Option<Rect> {
        let (_, sides) = self.asides.iter().find(|(i, _)| *i == part)?;
        Some(sides[usize::from(after)])
    }
}

/// The column of each of `kids`, and how many columns there are.
fn columns(kids: &[usize], waits: &[(usize, usize)]) -> (Vec<usize>, usize) {
    let at = |i: usize| kids.iter().position(|k| *k == i);
    let waits: Vec<(usize, usize)> = waits
        .iter()
        .filter_map(|(a, b)| Some((at(*a)?, at(*b)?)))
        .collect();
    // In the order they can be done; what waits in a circle (bad data) comes in no order at all.
    let mut open: Vec<usize> = (0..kids.len())
        .map(|i| waits.iter().filter(|(_, b)| *b == i).count())
        .collect();
    let mut order: Vec<usize> = (0..kids.len()).filter(|i| open[*i] == 0).collect();
    let mut next = 0;
    while let Some(&i) = order.get(next) {
        next += 1;
        for (_, b) in waits.iter().filter(|(a, _)| *a == i) {
            open[*b] -= 1;
            if open[*b] == 0 {
                order.push(*b);
            }
        }
    }
    let known = |i: usize| open[i] == 0;
    let mut early = vec![0_usize; kids.len()];
    for &i in &order {
        for (_, b) in waits.iter().filter(|(a, b)| *a == i && known(*b)) {
            early[*b] = early[*b].max(early[i] + 1);
        }
    }
    let last = early.iter().max().map_or(0, |m| m + 1);
    // As late as possible, so a task stands beside what it is for. What waits for nothing starts
    // now, so it stands in the first column.
    let mut late = vec![last.saturating_sub(1); kids.len()];
    for &i in order.iter().rev() {
        for (_, b) in waits.iter().filter(|(a, b)| *a == i && known(*b)) {
            late[i] = late[i].min(late[*b].saturating_sub(1));
        }
    }
    let column = (0..kids.len()).map(|i| {
        let first = !waits.iter().any(|(_, b)| *b == i);
        if first || !known(i) { 0 } else { late[i] }
    });
    (column.collect(), last)
}

/// Orders each column by where its lines go in the next one, from the last back, so that few cross.
fn untangle(cols: &mut [Vec<Slot>], ends: &[(usize, usize)]) {
    for c in (0..cols.len().saturating_sub(1)).rev() {
        let (left, right) = cols.split_at_mut(c + 1);
        let next = &right[0];
        let find = |s: Slot| next.iter().position(|x| *x == s);
        let rank = |s: Slot| {
            let mut to = Vec::new();
            for (n, (a, b)) in ends.iter().enumerate() {
                if s == Slot::Part(*a) || s == Slot::Lane(n) {
                    to.extend(find(Slot::Lane(n)).or_else(|| find(Slot::Part(*b))));
                }
            }
            #[allow(clippy::cast_precision_loss)] // columns are short.
            if to.is_empty() {
                f32::MAX
            } else {
                to.iter().sum::<usize>() as f32 / to.len() as f32
            }
        };
        let mut ranked: Vec<(f32, Slot)> = left[c].iter().map(|s| (rank(*s), *s)).collect();
        ranked.sort_by(|a, b| a.0.total_cmp(&b.0));
        left[c] = ranked.into_iter().map(|(_, s)| s).collect();
    }
}

#[cfg(test)]
#[path = "flow_tests.rs"]
mod tests;
