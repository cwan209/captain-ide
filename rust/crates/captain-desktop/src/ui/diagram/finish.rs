//! The last step of [`layout`](super::layout::flat): turn the top-down picture the graph's
//! way, place edge labels, and move everything to start at the margin.

use super::layout::{LABEL_GAP, MARGIN, Placed, Rect};
use super::parse::{Dir, Graph};

/// Turns top-down coordinates the graph's way, places labels and moves the
/// whole picture to start at the margin.
pub(super) fn finish(
    graph: &Graph,
    nodes: usize,
    rect: &dyn Fn(usize) -> Rect,
    routes: Vec<Vec<(f32, f32)>>,
    label_sizes: &[Option<(f32, f32)>],
    sideways: bool,
) -> Placed {
    let turn_pt = |(x, y): (f32, f32)| if sideways { (y, x) } else { (x, y) };
    let turn_rect = |r: Rect| {
        if sideways {
            Rect {
                x: r.y,
                y: r.x,
                w: r.h,
                h: r.w,
            }
        } else {
            r
        }
    };
    let mut out = Placed {
        nodes: (0..nodes).map(|v| turn_rect(rect(v))).collect(),
        routes: routes
            .into_iter()
            .map(|r| r.into_iter().map(turn_pt).collect())
            .collect(),
        ..Placed::default()
    };
    mirror(&mut out, graph.dir);
    let loops: Vec<bool> = graph.edges.iter().map(|e| e.from == e.to).collect();
    out.labels = labels(&out.routes, label_sizes, &loops);
    shift_to_margin(&mut out);
    out
}

/// `RL` and `BT` are `LR` and `TD` mirrored.
fn mirror(out: &mut Placed, dir: Dir) {
    let (full_w, full_h) = extent(&out.nodes, &out.routes);
    let (flip_x, flip_y) = (dir == Dir::Left, dir == Dir::Up);
    for r in &mut out.nodes {
        if flip_x {
            r.x = full_w - r.right();
        }
        if flip_y {
            r.y = full_h - r.bottom();
        }
    }
    for pt in out.routes.iter_mut().flatten() {
        if flip_x {
            pt.0 = full_w - pt.0;
        }
        if flip_y {
            pt.1 = full_h - pt.1;
        }
    }
}

/// A label sits on the middle of its route's first segment, in the gap kept for it.
/// A self-loop's label sits just outside the loop instead, on the side the loop sticks out.
fn labels(
    routes: &[Vec<(f32, f32)>],
    sizes: &[Option<(f32, f32)>],
    loops: &[bool],
) -> Vec<Option<Rect>> {
    routes
        .iter()
        .zip(sizes.iter().chain(std::iter::repeat(&None)))
        .zip(loops.iter().chain(std::iter::repeat(&false)))
        .map(|((r, s), &is_loop)| {
            let (lw, lh) = (*s)?;
            if is_loop {
                return loop_label(r, lw, lh);
            }
            let (a, b) = (r.first()?, r.get(1)?);
            Some(Rect {
                x: f32::midpoint(a.0, b.0) - lw / 2.,
                y: f32::midpoint(a.1, b.1) - lh / 2.,
                w: lw,
                h: lh,
            })
        })
        .collect()
}

fn loop_label(route: &[(f32, f32)], lw: f32, lh: f32) -> Option<Rect> {
    let (start, out, back) = (route.first()?, route.get(1)?, route.get(2)?);
    let mid = (f32::midpoint(out.0, back.0), f32::midpoint(out.1, back.1));
    let away = (out.0 - start.0, out.1 - start.1);
    let at = if away.0.abs() >= away.1.abs() {
        let left = if away.0 > 0. {
            mid.0 + LABEL_GAP
        } else {
            mid.0 - LABEL_GAP - lw
        };
        (left, mid.1 - lh / 2.)
    } else {
        let top = if away.1 > 0. {
            mid.1 + LABEL_GAP
        } else {
            mid.1 - LABEL_GAP - lh
        };
        (mid.0 - lw / 2., top)
    };
    Some(Rect {
        x: at.0,
        y: at.1,
        w: lw,
        h: lh,
    })
}

fn boxes(out: &Placed) -> impl Iterator<Item = &Rect> + Clone {
    out.nodes
        .iter()
        .chain(&out.groups)
        .chain(out.labels.iter().flatten())
        .filter(|r| r.w > 0. || r.h > 0.)
}

fn shift_to_margin(out: &mut Placed) {
    let pts = || out.routes.iter().flatten();
    let min_x = boxes(out)
        .map(|r| r.x)
        .chain(pts().map(|p| p.0))
        .fold(f32::MAX, f32::min);
    let min_y = boxes(out)
        .map(|r| r.y)
        .chain(pts().map(|p| p.1))
        .fold(f32::MAX, f32::min);
    let (dx, dy) = (MARGIN - min_x, MARGIN - min_y);
    for r in out
        .nodes
        .iter_mut()
        .chain(&mut out.groups)
        .chain(out.labels.iter_mut().flatten())
    {
        r.x += dx;
        r.y += dy;
    }
    for pt in out.routes.iter_mut().flatten() {
        pt.0 += dx;
        pt.1 += dy;
    }
    let all: Vec<Rect> = boxes(out).copied().collect();
    let (full_w, full_h) = extent(&all, &out.routes);
    out.width = full_w + MARGIN;
    out.height = full_h + MARGIN;
}

fn extent(rects: &[Rect], routes: &[Vec<(f32, f32)>]) -> (f32, f32) {
    let w = rects.iter().map(Rect::right).fold(0., f32::max);
    let h = rects.iter().map(Rect::bottom).fold(0., f32::max);
    routes
        .iter()
        .flatten()
        .fold((w, h), |(w, h), p| (w.max(p.0), h.max(p.1)))
}
