//! Moving the selection with the keyboard and the pointer over a top-down diagram: ↑ goes to the
//! parent, ↓ to the first child, ← → to the nearest box on the same level, as the eye moves.

use super::viewport::Rect;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dir {
    Up,
    Down,
    Left,
    Right,
}

/// The box `from` moves to, or None at an edge. `parents[i]` is box i's parent index and
/// `depths[i]` its level; `boxes` are their rectangles, all three in the same order.
#[must_use]
pub fn step(
    from: usize,
    dir: Dir,
    parents: &[Option<usize>],
    depths: &[usize],
    boxes: &[Rect],
) -> Option<usize> {
    let here = boxes.get(from)?;
    let depth = *depths.get(from)?;
    match dir {
        Dir::Up => parents.get(from).copied().flatten(),
        Dir::Down => parents.iter().position(|p| *p == Some(from)),
        Dir::Left | Dir::Right => {
            let cx = here.x + here.w / 2.0;
            (0..boxes.len())
                .filter(|&i| i != from && depths.get(i) == Some(&depth))
                .filter_map(|i| {
                    let b = boxes.get(i)?;
                    let d = b.x + b.w / 2.0 - cx;
                    let ahead = if dir == Dir::Left { d < 0.0 } else { d > 0.0 };
                    ahead.then_some((i, d.abs()))
                })
                .min_by(|a, b| a.1.total_cmp(&b.1))
                .map(|(i, _)| i)
        }
    }
}

/// The box under a content point; the last drawn wins where boxes overlap.
#[must_use]
pub fn hit(boxes: &[Rect], x: f32, y: f32) -> Option<usize> {
    boxes.iter().rposition(|b| b.contains(x, y))
}

#[cfg(test)]
mod tests {
    use super::*;

    // root over a, b; a over a1, a2. Leaves a1, a2, b side by side.
    fn tree() -> (Vec<Option<usize>>, Vec<usize>, Vec<Rect>) {
        let r = |x: f32, y: f32| Rect {
            x,
            y,
            w: 100.0,
            h: 50.0,
        };
        (
            vec![None, Some(0), Some(0), Some(1), Some(1)],
            vec![0, 1, 1, 2, 2],
            vec![
                r(120.0, 0.0),
                r(60.0, 100.0),
                r(240.0, 100.0),
                r(0.0, 200.0),
                r(120.0, 200.0),
            ],
        )
    }

    #[test]
    fn arrows_follow_the_shape_of_the_tree() {
        let (p, d, b) = tree();
        let go = |from, dir| step(from, dir, &p, &d, &b);
        assert_eq!(go(0, Dir::Down), Some(1));
        assert_eq!(go(1, Dir::Down), Some(3));
        assert_eq!(go(3, Dir::Up), Some(1));
        assert_eq!(go(0, Dir::Up), None);
        assert_eq!(go(1, Dir::Right), Some(2));
        assert_eq!(go(2, Dir::Left), Some(1));
        assert_eq!(go(2, Dir::Right), None);
        assert_eq!(go(3, Dir::Right), Some(4));
        assert_eq!(go(2, Dir::Down), None);
        assert_eq!(go(9, Dir::Down), None);
    }

    #[test]
    fn hit_finds_the_box_under_the_pointer() {
        let (_, _, b) = tree();
        assert_eq!(hit(&b, 130.0, 210.0), Some(4));
        assert_eq!(hit(&b, 110.0, 210.0), None);
    }
}
