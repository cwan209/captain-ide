//! Box-drawing and block characters as rectangles in a unit cell, so lines meet across cells and
//! rows with no gap whatever the font's line height. Characters not listed fall back to the glyph.

/// A rectangle in cell units: x, y, width, height in 0..=1; `alpha` < 1 for shade blocks.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub alpha: f32,
}

const fn r(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect {
        x,
        y,
        w,
        h,
        alpha: 1.0,
    }
}

/// Which arms a line character has, and how heavy: (left, right, up, down), 0 none, 1 light, 2 heavy.
fn arms(c: char) -> Option<[u8; 4]> {
    Some(match c {
        '─' => [1, 1, 0, 0],
        '━' => [2, 2, 0, 0],
        '│' => [0, 0, 1, 1],
        '┃' => [0, 0, 2, 2],
        '┌' => [0, 1, 0, 1],
        '┐' => [1, 0, 0, 1],
        '└' => [0, 1, 1, 0],
        '┘' => [1, 0, 1, 0],
        '├' => [0, 1, 1, 1],
        '┤' => [1, 0, 1, 1],
        '┬' => [1, 1, 0, 1],
        '┴' => [1, 1, 1, 0],
        '┼' => [1, 1, 1, 1],
        '┏' => [0, 2, 0, 2],
        '┓' => [2, 0, 0, 2],
        '┗' => [0, 2, 2, 0],
        '┛' => [2, 0, 2, 0],
        '╴' => [1, 0, 0, 0],
        '╶' => [0, 1, 0, 0],
        '╵' => [0, 0, 1, 0],
        '╷' => [0, 0, 0, 1],
        _ => return None,
    })
}

/// Double-line characters: which arms (left, right, up, down) they have.
fn double_arms(c: char) -> Option<[bool; 4]> {
    Some(match c {
        '═' => [true, true, false, false],
        '║' => [false, false, true, true],
        '╔' => [false, true, false, true],
        '╗' => [true, false, false, true],
        '╚' => [false, true, true, false],
        '╝' => [true, false, true, false],
        '╠' => [false, true, true, true],
        '╣' => [true, false, true, true],
        '╦' => [true, true, false, true],
        '╩' => [true, true, true, false],
        '╬' => [true, true, true, true],
        _ => return None,
    })
}

/// Two 1 px lines per arm, `gap` px either side of the centre. Where arms meet, the outer lines
/// turn the corner and the inner ones stop at the crossing line, as in a printed ╔═╗.
fn double(a: [bool; 4], cell_w: f32, cell_h: f32) -> Vec<Rect> {
    let [left, right, up, down] = a;
    let gx = (cell_w / 5.0).max(1.5) / cell_w;
    let gy = (cell_w / 5.0).max(1.5) / cell_h;
    let (tw, th) = (1.0 / cell_w, 1.0 / cell_h);
    let (cx, cy) = (0.5, 0.5);
    // Where a line along one axis stops: short of the crossing (at the near line) when an arm
    // goes that way on its own side, past it (the far line) when one goes the other way only.
    let stop = |near: bool, far: bool, c: f32, g: f32| {
        if near {
            c - g
        } else if far {
            c + g
        } else {
            c
        }
    };
    let mut out = Vec::new();
    let mut h = |y: f32, x0: f32, x1: f32| {
        if x1 > x0 {
            out.push(r(x0, y - th / 2.0, x1 - x0 + tw / 2.0, th));
        }
    };
    // Upper and lower horizontal lines.
    if left {
        h(cy - gy, 0.0, stop(up, down, cx, gx));
        h(cy + gy, 0.0, stop(down, up, cx, gx));
    }
    if right {
        h(cy - gy, 2.0 * cx - stop(up, down, cx, gx), 1.0);
        h(cy + gy, 2.0 * cx - stop(down, up, cx, gx), 1.0);
    }
    let mut v = |x: f32, y0: f32, y1: f32| {
        if y1 > y0 {
            out.push(r(x - tw / 2.0, y0, tw, y1 - y0 + th / 2.0));
        }
    };
    if up {
        v(cx - gx, 0.0, stop(left, right, cy, gy));
        v(cx + gx, 0.0, stop(right, left, cy, gy));
    }
    if down {
        v(cx - gx, 2.0 * cy - stop(left, right, cy, gy), 1.0);
        v(cx + gx, 2.0 * cy - stop(right, left, cy, gy), 1.0);
    }
    out
}

/// The rounded corners: drawn as a curve by the painter. (left, right, up, down) arms.
#[must_use]
pub fn rounded(c: char) -> Option<[bool; 4]> {
    Some(match c {
        '╭' => [false, true, false, true],
        '╮' => [true, false, false, true],
        '╰' => [false, true, true, false],
        '╯' => [true, false, true, false],
        _ => return None,
    })
}

/// Rectangles for `c` in a cell `cell_w` × `cell_h` pixels wide (stroke widths are in pixels, so a
/// light line is 1 px at any size and the arms meet at the centre).
#[must_use]
pub fn rects(c: char, cell_w: f32, cell_h: f32) -> Option<Vec<Rect>> {
    if let Some(block) = block(c) {
        return Some(block);
    }
    if let Some(a) = double_arms(c) {
        return Some(double(a, cell_w, cell_h));
    }
    let a = arms(c)?;
    let stroke = |weight: u8| if weight == 2 { 2.0 } else { 1.0 };
    let mut out = Vec::new();
    let (cx, cy) = (0.5, 0.5);
    // Horizontal arms: half cell each, centred vertically; vertical likewise.
    for (weight, x0, x1) in [(a[0], 0.0, cx), (a[1], cx, 1.0)] {
        if weight > 0 {
            let h = stroke(weight) / cell_h;
            // Overlap the centre by half a stroke so corners close.
            let half_w = stroke(a[2].max(a[3]).max(1)) / cell_w / 2.0;
            let (x0, x1) = if x0 < cx {
                (x0, cx + half_w)
            } else {
                (cx - half_w, x1)
            };
            out.push(r(x0, cy - h / 2.0, x1 - x0, h));
        }
    }
    for (weight, y0, y1) in [(a[2], 0.0, cy), (a[3], cy, 1.0)] {
        if weight > 0 {
            let w = stroke(weight) / cell_w;
            out.push(r(cx - w / 2.0, y0, w, y1 - y0));
        }
    }
    Some(out)
}

fn block(c: char) -> Option<Vec<Rect>> {
    let eighth = |n: f32| n / 8.0;
    let shade = |alpha: f32| {
        vec![Rect {
            alpha,
            ..r(0.0, 0.0, 1.0, 1.0)
        }]
    };
    Some(match c {
        '█' => vec![r(0.0, 0.0, 1.0, 1.0)],
        '▀' => vec![r(0.0, 0.0, 1.0, 0.5)],
        '▄' => vec![r(0.0, 0.5, 1.0, 0.5)],
        '▌' => vec![r(0.0, 0.0, 0.5, 1.0)],
        '▐' => vec![r(0.5, 0.0, 0.5, 1.0)],
        '░' => shade(0.25),
        '▒' => shade(0.5),
        '▓' => shade(0.75),
        // Lower n/8 blocks (progress bars, sparklines).
        '▁'..='▇' => {
            let n = f32::from(u8::try_from(c as u32 - 0x2580).unwrap_or(0));
            vec![r(0.0, 1.0 - eighth(n), 1.0, eighth(n))]
        }
        // Left n/8 blocks: ▉ is 7/8 … ▏ is 1/8.
        '▉'..='▏' => {
            let n = 8.0 - f32::from(u8::try_from(c as u32 - 0x2588).unwrap_or(0));
            vec![r(0.0, 0.0, eighth(n), 1.0)]
        }
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn horizontal_line_spans_the_cell_and_vertical_meets_rows() {
        let h = rects('─', 8.0, 16.0).unwrap_or_default();
        let left = h.iter().map(|r| r.x).fold(1.0, f32::min);
        let right = h.iter().map(|r| r.x + r.w).fold(0.0, f32::max);
        assert!(left <= 0.0 && right >= 1.0);
        let v = rects('│', 8.0, 16.0).unwrap_or_default();
        let top = v.iter().map(|r| r.y).fold(1.0, f32::min);
        let bottom = v.iter().map(|r| r.y + r.h).fold(0.0, f32::max);
        assert!(top <= 0.0 && bottom >= 1.0);
    }

    #[test]
    fn rounded_corners_are_curves_not_rects() {
        assert_eq!(rects('╭', 8.0, 16.0), None);
        assert_eq!(rounded('╭'), Some([false, true, false, true]));
        assert_eq!(rounded('┌'), None);
    }

    /// Whether some rect covers the point (in cell units).
    fn covers(v: &[Rect], x: f32, y: f32) -> bool {
        v.iter()
            .any(|r| x >= r.x && x <= r.x + r.w && y >= r.y && y <= r.y + r.h)
    }

    #[test]
    fn double_lines_are_two_lines_and_corners_nest() {
        let (w, h) = (10.0, 20.0);
        let g = 2.0 / w; // gap: cell_w / 5 px
        let gy = 2.0 / h;
        let eq = rects('═', w, h).unwrap_or_default();
        assert_eq!(eq.len(), 4, "two lines, each in two arms");
        assert!(covers(&eq, 0.01, 0.5 - gy) && covers(&eq, 0.99, 0.5 + gy));
        assert!(!covers(&eq, 0.5, 0.5), "a gap between the lines");
        // ╔: the outer line turns the corner at (cx - g, cy - g), the inner one at (cx + g, cy + g).
        let tl = rects('╔', w, h).unwrap_or_default();
        assert!(covers(&tl, 0.5 - g, 0.99) && covers(&tl, 0.99, 0.5 - gy));
        assert!(covers(&tl, 0.5 + g, 0.99) && covers(&tl, 0.99, 0.5 + gy));
        assert!(!covers(&tl, 0.2, 0.5 - gy), "nothing left of the corner");
        // ╬: four corners, the centre open.
        let x = rects('╬', w, h).unwrap_or_default();
        assert!(!covers(&x, 0.5, 0.5));
        assert!(covers(&x, 0.01, 0.5 - gy) && covers(&x, 0.5 - g, 0.01));
    }

    #[test]
    fn blocks_and_shades() {
        assert_eq!(rects('▄', 8.0, 16.0), Some(vec![r(0.0, 0.5, 1.0, 0.5)]));
        assert_eq!(rects('▁', 8.0, 16.0), Some(vec![r(0.0, 0.875, 1.0, 0.125)]));
        assert_eq!(rects('▏', 8.0, 16.0), Some(vec![r(0.0, 0.0, 0.125, 1.0)]));
        assert_eq!(rects('▒', 8.0, 16.0).map(|v| v[0].alpha), Some(0.5));
        assert_eq!(rects('x', 8.0, 16.0), None);
    }
}
