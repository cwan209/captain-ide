//! Binary split tree, the same shape tmux (`layout_cell`) and herdr (`Node::Split`) use.
//! A split keeps a ratio rather than absolute sizes so that a client resize keeps proportions.

pub type PaneId = u32;

/// `Horizontal` puts the children side by side (a vertical border line between them);
/// `Vertical` stacks them (a horizontal border line).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Split {
    Horizontal,
    Vertical,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Left,
    Right,
    Up,
    Down,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Rect {
    pub x: u16,
    pub y: u16,
    pub w: u16,
    pub h: u16,
}

impl Rect {
    #[must_use]
    pub fn contains(&self, x: u16, y: u16) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Node {
    Leaf(PaneId),
    Split {
        dir: Split,
        ratio: f32,
        a: Box<Node>,
        b: Box<Node>,
    },
}

/// A border between two children of a split, as found under the mouse.
#[derive(Clone, Debug, PartialEq)]
pub struct Border {
    /// Path from the root to the split node: `false` = first child, `true` = second.
    pub path: Vec<bool>,
    pub dir: Split,
    /// The area the split node occupies; the drag position is measured against it.
    pub area: Rect,
}

/// Cells taken by the first child of a split, leaving one cell for the border and
/// at least one cell for each child.
fn first_len(total: u16, ratio: f32) -> u16 {
    if total < 3 {
        return total.saturating_sub(1).min(1);
    }
    let avail = f32::from(total - 1);
    let len = (avail * ratio).round();
    // Clamped to 1..total-2 first, so the cast neither truncates nor loses a sign.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let len = len.clamp(1.0, avail - 1.0) as u16;
    len
}

fn split_rects(area: Rect, dir: Split, ratio: f32) -> (Rect, Rect, Rect) {
    match dir {
        Split::Horizontal => {
            let aw = first_len(area.w, ratio);
            let a = Rect { w: aw, ..area };
            let border = Rect {
                x: area.x + aw,
                w: 1.min(area.w.saturating_sub(aw)),
                ..area
            };
            let b = Rect {
                x: area.x + aw + 1,
                w: area.w.saturating_sub(aw + 1),
                ..area
            };
            (a, border, b)
        }
        Split::Vertical => {
            let ah = first_len(area.h, ratio);
            let a = Rect { h: ah, ..area };
            let border = Rect {
                y: area.y + ah,
                h: 1.min(area.h.saturating_sub(ah)),
                ..area
            };
            let b = Rect {
                y: area.y + ah + 1,
                h: area.h.saturating_sub(ah + 1),
                ..area
            };
            (a, border, b)
        }
    }
}

impl Node {
    pub fn panes(&self, area: Rect, out: &mut Vec<(PaneId, Rect)>) {
        match self {
            Node::Leaf(id) => out.push((*id, area)),
            Node::Split { dir, ratio, a, b } => {
                let (ra, _, rb) = split_rects(area, *dir, *ratio);
                a.panes(ra, out);
                b.panes(rb, out);
            }
        }
    }

    /// Border cells with the split direction, for drawing.
    pub fn borders(&self, area: Rect, out: &mut Vec<(Rect, Split)>) {
        if let Node::Split { dir, ratio, a, b } = self {
            let (ra, border, rb) = split_rects(area, *dir, *ratio);
            out.push((border, *dir));
            a.borders(ra, out);
            b.borders(rb, out);
        }
    }

    #[must_use]
    pub fn border_at(&self, area: Rect, x: u16, y: u16) -> Option<Border> {
        let mut path = Vec::new();
        self.border_at_inner(area, x, y, &mut path)
    }

    fn border_at_inner(&self, area: Rect, x: u16, y: u16, path: &mut Vec<bool>) -> Option<Border> {
        let Node::Split { dir, ratio, a, b } = self else {
            return None;
        };
        let (ra, border, rb) = split_rects(area, *dir, *ratio);
        if border.contains(x, y) {
            return Some(Border {
                path: path.clone(),
                dir: *dir,
                area,
            });
        }
        for (child, r, side) in [(a, ra, false), (b, rb, true)] {
            if r.contains(x, y) {
                path.push(side);
                let found = child.border_at_inner(r, x, y, path);
                path.pop();
                return found;
            }
        }
        None
    }

    fn at_path_mut(&mut self, path: &[bool]) -> Option<&mut Node> {
        let Some((first, rest)) = path.split_first() else {
            return Some(self);
        };
        match self {
            Node::Leaf(_) => None,
            Node::Split { a, b, .. } => {
                if *first {
                    b.at_path_mut(rest)
                } else {
                    a.at_path_mut(rest)
                }
            }
        }
    }

    /// Moves a border so it sits under the mouse; `pos` is an absolute column or row.
    pub fn drag(&mut self, border: &Border, pos: u16) -> bool {
        let Some(Node::Split { dir, ratio, .. }) = self.at_path_mut(&border.path) else {
            return false;
        };
        let (start, len) = match dir {
            Split::Horizontal => (border.area.x, border.area.w),
            Split::Vertical => (border.area.y, border.area.h),
        };
        if len < 3 {
            return false;
        }
        let first = f32::from(pos.saturating_sub(start));
        let new = (first / f32::from(len - 1)).clamp(0.0, 1.0);
        let changed = (new - *ratio).abs() > f32::EPSILON;
        *ratio = new;
        changed
    }

    #[must_use]
    pub fn contains(&self, id: PaneId) -> bool {
        match self {
            Node::Leaf(p) => *p == id,
            Node::Split { a, b, .. } => a.contains(id) || b.contains(id),
        }
    }

    /// Replaces the leaf `target` with a split holding `target` first and `new` second.
    pub fn split(&mut self, target: PaneId, dir: Split, new: PaneId) -> bool {
        match self {
            Node::Leaf(p) if *p == target => {
                *self = Node::Split {
                    dir,
                    ratio: 0.5,
                    a: Box::new(Node::Leaf(target)),
                    b: Box::new(Node::Leaf(new)),
                };
                true
            }
            Node::Leaf(_) => false,
            Node::Split { a, b, .. } => a.split(target, dir, new) || b.split(target, dir, new),
        }
    }

    /// Removes a leaf; its sibling takes the parent's place. The root leaf cannot be removed.
    pub fn remove(&mut self, id: PaneId) -> bool {
        let Node::Split { a, b, .. } = self else {
            return false;
        };
        if matches!(**a, Node::Leaf(p) if p == id) {
            *self = std::mem::replace(&mut **b, Node::Leaf(0));
            return true;
        }
        if matches!(**b, Node::Leaf(p) if p == id) {
            *self = std::mem::replace(&mut **a, Node::Leaf(0));
            return true;
        }
        a.remove(id) || b.remove(id)
    }

    /// Keyboard resize: moves the nearest enclosing border of the matching orientation.
    pub fn nudge(&mut self, id: PaneId, dir: Direction, step: f32) -> bool {
        let want = match dir {
            Direction::Left | Direction::Right => Split::Horizontal,
            Direction::Up | Direction::Down => Split::Vertical,
        };
        let delta = match dir {
            Direction::Right | Direction::Down => step,
            Direction::Left | Direction::Up => -step,
        };
        self.nudge_inner(id, want, delta)
    }

    fn nudge_inner(&mut self, id: PaneId, want: Split, delta: f32) -> bool {
        let Node::Split { dir, ratio, a, b } = self else {
            return false;
        };
        let inner = if a.contains(id) {
            a.nudge_inner(id, want, delta)
        } else if b.contains(id) {
            b.nudge_inner(id, want, delta)
        } else {
            return false;
        };
        if inner {
            return true;
        }
        if *dir == want {
            *ratio = (*ratio + delta).clamp(0.05, 0.95);
            return true;
        }
        false
    }
}

/// The pane whose rectangle lies next to `from` in `dir`, preferring the most overlap and then the closest.
#[must_use]
pub fn neighbor(panes: &[(PaneId, Rect)], from: PaneId, dir: Direction) -> Option<PaneId> {
    let (_, r) = panes.iter().find(|(id, _)| *id == from)?;
    let overlap = |a0: u16, a1: u16, b0: u16, b1: u16| a1.min(b1).saturating_sub(a0.max(b0));
    panes
        .iter()
        .filter(|(id, _)| *id != from)
        .filter_map(|(id, o)| {
            let (dist, ov) = match dir {
                Direction::Left if o.x + o.w <= r.x => {
                    (r.x - (o.x + o.w), overlap(r.y, r.y + r.h, o.y, o.y + o.h))
                }
                Direction::Right if o.x >= r.x + r.w => {
                    (o.x - (r.x + r.w), overlap(r.y, r.y + r.h, o.y, o.y + o.h))
                }
                Direction::Up if o.y + o.h <= r.y => {
                    (r.y - (o.y + o.h), overlap(r.x, r.x + r.w, o.x, o.x + o.w))
                }
                Direction::Down if o.y >= r.y + r.h => {
                    (o.y - (r.y + r.h), overlap(r.x, r.x + r.w, o.x, o.x + o.w))
                }
                _ => return None,
            };
            (ov > 0).then_some((dist, std::cmp::Reverse(ov), *id))
        })
        .min()
        .map(|(_, _, id)| id)
}

#[cfg(test)]
mod tests {
    use super::*;

    const AREA: Rect = Rect {
        x: 0,
        y: 0,
        w: 81,
        h: 24,
    };

    fn panes(n: &Node) -> Vec<(PaneId, Rect)> {
        let mut v = Vec::new();
        n.panes(AREA, &mut v);
        v
    }

    #[test]
    fn split_side_by_side_leaves_one_border_column() {
        let mut n = Node::Leaf(1);
        assert!(n.split(1, Split::Horizontal, 2));
        let p = panes(&n);
        assert_eq!(
            p[0],
            (
                1,
                Rect {
                    x: 0,
                    y: 0,
                    w: 40,
                    h: 24
                }
            )
        );
        assert_eq!(
            p[1],
            (
                2,
                Rect {
                    x: 41,
                    y: 0,
                    w: 40,
                    h: 24
                }
            )
        );
    }

    #[test]
    fn drag_moves_border_to_mouse() {
        let mut n = Node::Leaf(1);
        n.split(1, Split::Horizontal, 2);
        let border = n.border_at(AREA, 40, 5);
        let Some(border) = border else {
            panic!("no border at the split column");
        };
        assert!(n.drag(&border, 20));
        let p = panes(&n);
        assert_eq!(p[0].1.w, 20);
        assert_eq!(p[1].1.x, 21);
        assert_eq!(p[1].1.w, 60);
    }

    #[test]
    fn drag_never_collapses_a_pane() {
        let mut n = Node::Leaf(1);
        n.split(1, Split::Vertical, 2);
        let Some(border) = n.border_at(AREA, 3, 12) else {
            panic!("no border");
        };
        n.drag(&border, 0);
        assert!(panes(&n).iter().all(|(_, r)| r.h >= 1));
        n.drag(&border, 500);
        assert!(panes(&n).iter().all(|(_, r)| r.h >= 1));
    }

    #[test]
    fn nested_border_is_found_with_its_path() {
        let mut n = Node::Leaf(1);
        n.split(1, Split::Horizontal, 2);
        n.split(2, Split::Vertical, 3);
        let Some(b) = n.border_at(AREA, 60, 12) else {
            panic!("no nested border");
        };
        assert_eq!(b.path, vec![true]);
        assert_eq!(b.dir, Split::Vertical);
    }

    #[test]
    fn remove_promotes_sibling() {
        let mut n = Node::Leaf(1);
        n.split(1, Split::Horizontal, 2);
        n.split(2, Split::Vertical, 3);
        assert!(n.remove(2));
        assert_eq!(panes(&n).len(), 2);
        assert!(n.remove(1));
        assert_eq!(n, Node::Leaf(3));
        assert!(!n.remove(3));
    }

    #[test]
    fn neighbor_follows_geometry() {
        let mut n = Node::Leaf(1);
        n.split(1, Split::Horizontal, 2);
        n.split(2, Split::Vertical, 3);
        let p = panes(&n);
        assert_eq!(neighbor(&p, 1, Direction::Right), Some(2));
        assert_eq!(neighbor(&p, 2, Direction::Down), Some(3));
        assert_eq!(neighbor(&p, 3, Direction::Left), Some(1));
        assert_eq!(neighbor(&p, 1, Direction::Left), None);
    }

    #[test]
    fn nudge_moves_nearest_matching_border() {
        let mut n = Node::Leaf(1);
        n.split(1, Split::Horizontal, 2);
        n.split(2, Split::Vertical, 3);
        assert!(n.nudge(3, Direction::Left, 0.1));
        let p = panes(&n);
        assert!(p[0].1.w < 40);
    }
}
