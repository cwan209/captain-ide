//! Where the boxes and lines of the tree diagram go: one column per depth, one band of rows per
//! leaf, a parent level with its first child, and a lane right of each column for dependencies
//! between boxes of that column (siblings, mostly).
//!
//! Pure arithmetic on cells, so it is tested without a terminal.

/// Border, title row, meta row, border.
pub const BOX_H: u16 = 4;
/// Cells between a column's lane and the next column: two stub cells, trunk, two stub cells.
pub const TRUNK: u16 = 5;
/// Narrower than this a box keeps too little of a title to tell nodes apart: scroll instead.
pub const MIN_BOX_W: u16 = 18;
const MAX_BOX_W: u16 = 30;

/// A node to place: its depth and whether the next node is its child.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub id: String,
    pub depth: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Placed {
    pub id: String,
    pub depth: usize,
    pub x: u16,
    pub y: u16,
    /// Index of the parent box in [`Layout::boxes`].
    pub parent: Option<usize>,
    pub kids: Vec<usize>,
}

/// A dependency drawn as a line: `from` (the blocker) → `to` (the blocked), both box indices in
/// one column, through the lane cell `x`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DepPath {
    pub from: usize,
    pub to: usize,
    pub x: u16,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Layout {
    pub boxes: Vec<Placed>,
    pub deps: Vec<DepPath>,
    pub box_w: u16,
    pub width: u16,
    pub height: u16,
}

impl Layout {
    /// `rows` depth-first, as the list shows them (folded subtrees left out); `deps` as
    /// (blocker, blocked) ids; `avail` the width boxes are sized to fill.
    #[must_use]
    pub fn new(rows: &[Row], deps: &[(String, String)], avail: u16) -> Self {
        let mut boxes: Vec<Placed> = Vec::with_capacity(rows.len());
        let mut stack: Vec<usize> = Vec::new();
        let mut cursor: u16 = 0;
        for (i, r) in rows.iter().enumerate() {
            stack.truncate(r.depth);
            let parent = stack.last().copied().filter(|_| r.depth > 0);
            if let Some(p) = parent.and_then(|p| boxes.get_mut(p)) {
                p.kids.push(i);
            }
            boxes.push(Placed {
                id: r.id.clone(),
                depth: r.depth,
                x: 0,
                y: cursor,
                parent,
                kids: Vec::new(),
            });
            stack.push(i);
            // A parent shares its first child's band; only a leaf moves the next box down.
            let leaf = rows.get(i + 1).is_none_or(|n| n.depth <= r.depth);
            if leaf {
                cursor = cursor.saturating_add(BOX_H);
            }
        }
        let cols = boxes.iter().map(|b| b.depth + 1).max().unwrap_or(0);
        let (tracks, mut paths) = lanes(&boxes, deps, cols);
        let lane_w: Vec<u16> = tracks
            .iter()
            .map(|t| if *t > 0 { t + 1 } else { 0 })
            .collect();
        let fixed: u16 = lane_w.iter().sum::<u16>()
            + TRUNK.saturating_mul(u16::try_from(cols.saturating_sub(1)).unwrap_or(0));
        let per = avail.saturating_sub(fixed) / u16::try_from(cols.max(1)).unwrap_or(1);
        let box_w = per.clamp(MIN_BOX_W, MAX_BOX_W);
        let mut col_x = Vec::with_capacity(cols);
        let mut x: u16 = 0;
        for w in &lane_w {
            col_x.push(x);
            x = x.saturating_add(box_w + w + TRUNK);
        }
        for b in &mut boxes {
            b.x = col_x.get(b.depth).copied().unwrap_or(0);
        }
        for p in &mut paths {
            // The lane starts one cell right of the box: that cell holds the stub or the arrow.
            let base = boxes.get(p.from).map_or(0, |b| b.x + box_w + 1);
            p.x += base;
        }
        let width = x.saturating_sub(TRUNK);
        Self {
            boxes,
            deps: paths,
            box_w,
            width,
            height: cursor,
        }
    }

    #[must_use]
    pub fn find(&self, id: &str) -> Option<&Placed> {
        self.boxes.iter().find(|b| b.id == id)
    }
}

/// The trunk's column between a parent's column and its children's.
#[must_use]
pub const fn trunk_x(child: &Placed) -> u16 {
    child.x.saturating_sub(3)
}

/// Per column, how many lane tracks its dependencies need, and each drawn dependency with its
/// track number (made into a cell x by the caller). Dependencies between columns are not drawn.
fn lanes(boxes: &[Placed], deps: &[(String, String)], cols: usize) -> (Vec<u16>, Vec<DepPath>) {
    let idx = |id: &str| boxes.iter().position(|b| b.id == id);
    let mut by_col: Vec<Vec<(u16, u16, usize, usize)>> = vec![Vec::new(); cols];
    for (blocker, blocked) in deps {
        let (Some(from), Some(to)) = (idx(blocker), idx(blocked)) else {
            continue;
        };
        let (Some(a), Some(b)) = (boxes.get(from), boxes.get(to)) else {
            continue;
        };
        if a.depth != b.depth || from == to {
            continue;
        }
        if let Some(c) = by_col.get_mut(a.depth) {
            c.push((a.y.min(b.y), a.y.max(b.y), from, to));
        }
    }
    let mut tracks = vec![0u16; cols];
    let mut out = Vec::new();
    for (col, spans) in by_col.iter_mut().enumerate() {
        // Short spans first, so they take the tracks nearest the boxes and long ones go outside.
        spans.sort_by_key(|(lo, hi, ..)| (hi - lo, *lo));
        let mut ends: Vec<Vec<(u16, u16)>> = Vec::new();
        for (lo, hi, from, to) in spans.iter().copied() {
            let t = ends
                .iter()
                .position(|used| used.iter().all(|(a, b)| hi < *a || lo > *b))
                .unwrap_or(ends.len());
            if t == ends.len() {
                ends.push(Vec::new());
            }
            if let Some(used) = ends.get_mut(t) {
                used.push((lo, hi));
            }
            out.push(DepPath {
                from,
                to,
                x: u16::try_from(t).unwrap_or(0),
            });
        }
        if let Some(n) = tracks.get_mut(col) {
            *n = u16::try_from(ends.len()).unwrap_or(0);
        }
    }
    (tracks, out)
}
