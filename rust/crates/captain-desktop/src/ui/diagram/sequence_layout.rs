//! Places a sequence diagram: participants side by side, far enough apart for the words between
//! them, then every step under the one before.

use super::layout::Rect;
use super::sequence::{Item, Sequence, Side};

const LINE: f32 = 16.;
const PAD: f32 = 12.;
/// Between two participants at least.
const GAP: f32 = 24.;
/// How far a message to oneself reaches out.
const LOOP: f32 = 28.;

#[derive(Debug, Default)]
pub struct Placed {
    pub width: f32,
    pub height: f32,
    pub people: Vec<Rect>,
    /// Where the participants' lines end.
    pub bottom: f32,
    pub arrows: Vec<Arrow>,
    pub notes: Vec<Words>,
    pub words: Vec<Words>,
    pub frames: Vec<Rect>,
    /// `else` lines: left, right, height.
    pub splits: Vec<(f32, f32, f32)>,
}

#[derive(Debug)]
pub struct Arrow {
    pub points: Vec<(f32, f32)>,
    pub dotted: bool,
    pub head: bool,
}

#[derive(Debug)]
pub struct Words {
    pub at: Rect,
    pub lines: Vec<String>,
}

/// A frame being filled: where it starts, the columns inside, and which words and splits are its
/// own, placed once its left side is known.
struct Open {
    top: f32,
    columns: Option<(usize, usize)>,
    labels: Vec<usize>,
    splits: Vec<usize>,
}

/// `measure` gives a line's width as drawn.
#[must_use]
pub fn layout(seq: &Sequence, measure: &dyn Fn(&str) -> f32) -> Placed {
    let wide = |lines: &[String]| lines.iter().map(|l| measure(l)).fold(0., f32::max);
    let high = |lines: &[String]| lines.iter().map(|_| LINE).sum::<f32>();
    let x = columns(seq, &wide);
    let mut out = Placed::default();
    let head = seq.people.iter().map(|n| high(n)).fold(LINE, f32::max) + PAD;
    for (name, x) in seq.people.iter().zip(&x) {
        let w = wide(name) + 2. * PAD;
        out.people.push(rect(x - w / 2., 0., w, head));
    }
    let mut y = head + PAD;
    let mut open: Vec<Open> = Vec::new();
    for item in &seq.items {
        match item {
            Item::Message {
                from,
                to,
                text,
                dotted,
                head,
            } => {
                reach(&mut open, *from, *to);
                let (w, h) = (wide(text) + 8., high(text));
                let (start, end) = (x[*from], x[*to]);
                let points = if from == to {
                    let words = rect(start + LOOP + 4., y, w, h.max(LINE));
                    out.words.push(Words {
                        at: words,
                        lines: text.clone(),
                    });
                    let low = y + h.max(LINE) + 4.;
                    let points = vec![
                        (start, y + 4.),
                        (start + LOOP, y + 4.),
                        (start + LOOP, low),
                        (start, low),
                    ];
                    y = low + PAD;
                    points
                } else {
                    out.words.push(Words {
                        at: rect(f32::midpoint(start, end) - w / 2., y, w, h),
                        lines: text.clone(),
                    });
                    y += h + 4.;
                    let points = vec![(start, y), (end, y)];
                    y += PAD;
                    points
                };
                out.arrows.push(Arrow {
                    points,
                    dotted: *dotted,
                    head: *head,
                });
            }
            Item::Note {
                side,
                from,
                to,
                text,
            } => {
                reach(&mut open, *from, *to);
                let h = high(text) + PAD;
                out.notes.push(Words {
                    at: note(*side, (x[*from], x[*to]), y, (wide(text) + 2. * PAD, h)),
                    lines: text.clone(),
                });
                y += h + PAD;
            }
            Item::Open(label) => {
                open.push(Open {
                    top: y,
                    columns: None,
                    labels: vec![out.words.len()],
                    splits: Vec::new(),
                });
                y += head_line(&mut out, label, y, measure);
            }
            Item::Split(label) => {
                if let Some(o) = open.last_mut() {
                    o.labels.push(out.words.len());
                    o.splits.push(out.splits.len());
                }
                out.splits.push((0., 0., y));
                y += head_line(&mut out, label, y, measure);
            }
            Item::Close => {
                if let Some(o) = open.pop() {
                    close(&mut out, &o, &x, y);
                }
                y += PAD;
            }
        }
    }
    out.bottom = y;
    out.height = y + 2.;
    fit(&mut out);
    out
}

fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect { x, y, w, h }
}

/// Where a note goes: beside its column, or over the columns between the two middles.
fn note(side: Side, (from, to): (f32, f32), y: f32, (w, h): (f32, f32)) -> Rect {
    let w = w.max(to - from + 2. * PAD);
    let left = match side {
        Side::Over => f32::midpoint(from, to) - w / 2.,
        Side::Left => from - w - 6.,
        Side::Right => to + 6.,
    };
    rect(left, y, w, h)
}

/// Adds a frame's or `else` label and gives its height; its left side comes with the frame's.
fn head_line(out: &mut Placed, label: &str, y: f32, measure: &dyn Fn(&str) -> f32) -> f32 {
    out.words.push(Words {
        at: rect(0., y + 2., measure(label) + 8., LINE),
        lines: vec![label.to_owned()],
    });
    LINE + PAD
}

/// The participants' middles.
fn columns(seq: &Sequence, wide: &dyn Fn(&[String]) -> f32) -> Vec<f32> {
    let half: Vec<f32> = seq.people.iter().map(|n| wide(n) / 2. + PAD).collect();
    let mut gaps: Vec<f32> = half.windows(2).map(|w| w[0] + w[1] + GAP).collect();
    // What must fit between two columns; the narrowest spans first, so that a long one only
    // adds what the short ones left missing.
    let mut needs: Vec<(usize, usize, f32)> = Vec::new();
    for item in &seq.items {
        match item {
            Item::Message { from, to, text, .. } if from == to => {
                needs.push((*from, from + 1, wide(text) + LOOP + GAP));
            }
            Item::Message { from, to, text, .. } => {
                needs.push((*from.min(to), *from.max(to), wide(text) + GAP + PAD));
            }
            Item::Note {
                side: Side::Right,
                to,
                text,
                ..
            } => needs.push((*to, to + 1, wide(text) + 2. * PAD + GAP)),
            Item::Note {
                side: Side::Left,
                from,
                text,
                ..
            } if *from > 0 => needs.push((from - 1, *from, wide(text) + 2. * PAD + GAP)),
            _ => {}
        }
    }
    needs.sort_by_key(|(a, b, _)| b - a);
    for (a, b, need) in needs {
        if let Some(span) = gaps.get_mut(a..b) {
            let missing = need - span.iter().sum::<f32>();
            if let (true, Some(last)) = (missing > 0., span.last_mut()) {
                *last += missing;
            }
        }
    }
    let mut x = vec![0.];
    for g in gaps {
        x.push(x[x.len() - 1] + g);
    }
    x
}

/// Every open frame goes around these columns.
fn reach(open: &mut [Open], a: usize, b: usize) {
    let (a, b) = (a.min(b), a.max(b));
    for o in open {
        let (l, r) = o.columns.unwrap_or((a, b));
        o.columns = Some((l.min(a), r.max(b)));
    }
}

/// Draws the frame around everything placed since it opened.
fn close(out: &mut Placed, o: &Open, x: &[f32], y: f32) {
    let (first, last) = o.columns.unwrap_or((0, x.len() - 1));
    let (mut left, mut right) = (x[first] - 2. * PAD, x[last] + 2. * PAD);
    let own = |i: &usize| !o.labels.contains(i);
    let words = out.words.iter().enumerate();
    let words = words.filter(|(i, _)| own(i)).map(|(_, w)| &w.at);
    let inside = out.notes.iter().map(|n| &n.at).chain(words);
    for r in inside.chain(&out.frames).filter(|r| r.y > o.top) {
        left = left.min(r.x - 8.);
        right = right.max(r.right() + 8.);
    }
    for &i in &o.labels {
        out.words[i].at.x = left + 6.;
        right = right.max(out.words[i].at.right() + 6.);
    }
    for &i in &o.splits {
        (out.splits[i].0, out.splits[i].1) = (left, right);
    }
    out.frames.push(rect(left, o.top, right - left, y - o.top));
}

/// Moves everything so that the leftmost thing starts at the edge.
fn fit(out: &mut Placed) {
    let rects = || {
        let words = out.notes.iter().chain(&out.words).map(|w| &w.at);
        out.people.iter().chain(&out.frames).chain(words)
    };
    let left = rects().map(|r| r.x).fold(f32::MAX, f32::min) - 1.;
    let right = rects().map(Rect::right).fold(0., f32::max);
    let right = out
        .arrows
        .iter()
        .flat_map(|a| &a.points)
        .map(|p| p.0)
        .fold(right, f32::max);
    out.width = right - left + 1.;
    let words = out
        .notes
        .iter_mut()
        .chain(&mut out.words)
        .map(|w| &mut w.at);
    for r in out.people.iter_mut().chain(&mut out.frames).chain(words) {
        r.x -= left;
    }
    for p in out.arrows.iter_mut().flat_map(|a| &mut a.points) {
        p.0 -= left;
    }
    for s in &mut out.splits {
        s.0 -= left;
        s.1 -= left;
    }
}
