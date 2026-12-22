//! Cell colours and attributes, and the SGR sequence that sets them, for `Screen::snapshot_ansi`.

use std::fmt::Write as _;

use alacritty_terminal::Term;
use alacritty_terminal::term::cell::{Cell, Flags};
use alacritty_terminal::vte::ansi::Color;

use crate::screen::Collector;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(crate) enum Col {
    #[default]
    Default,
    Idx(u8),
    Rgb(u8, u8, u8),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(crate) struct Style {
    pub(crate) fg: Col,
    pub(crate) bg: Col,
    pub(crate) attrs: u16,
}

const BOLD: u16 = 1;
const DIM: u16 = 2;
const ITALIC: u16 = 4;
const UNDERLINE: u16 = 8;
const INVERSE: u16 = 16;
const STRIKE: u16 = 32;
const HIDDEN: u16 = 64;
const UNDERCURL: u16 = 128;

fn sat_u8(v: usize) -> u8 {
    u8::try_from(v).unwrap_or(u8::MAX)
}

fn map_color(c: Color, term: &Term<Collector>) -> Col {
    let colors = term.colors();
    let lookup = |i: usize, fallback: Col| match colors[i] {
        Some(rgb) => Col::Rgb(rgb.r, rgb.g, rgb.b),
        None => fallback,
    };
    match c {
        Color::Spec(rgb) => Col::Rgb(rgb.r, rgb.g, rgb.b),
        Color::Indexed(i) => lookup(usize::from(i), Col::Idx(i)),
        Color::Named(n) => {
            let n = n as usize;
            match n {
                // Named colours 0..16 are the same slots as indexed 0..16.
                0..=15 => lookup(n, Col::Idx(sat_u8(n))),
                // Dim variants (259..=266) fall back to their base colour; the DIM attribute is kept.
                259..=266 => lookup(n, Col::Idx(sat_u8(n - 259))),
                _ => lookup(n, Col::Default),
            }
        }
    }
}

pub(crate) fn cell_style(cell: &Cell, term: &Term<Collector>) -> Style {
    Style {
        fg: map_color(cell.fg, term),
        bg: map_color(cell.bg, term),
        attrs: map_flags(cell.flags),
    }
}

fn map_flags(f: Flags) -> u16 {
    let mut a = 0;
    for (flag, bit) in [
        (Flags::BOLD, BOLD),
        (Flags::DIM, DIM),
        (Flags::ITALIC, ITALIC),
        (Flags::UNDERLINE, UNDERLINE),
        (Flags::DOUBLE_UNDERLINE, UNDERLINE),
        (Flags::DOTTED_UNDERLINE, UNDERLINE),
        (Flags::DASHED_UNDERLINE, UNDERLINE),
        (Flags::UNDERCURL, UNDERCURL),
        (Flags::INVERSE, INVERSE),
        (Flags::STRIKEOUT, STRIKE),
        (Flags::HIDDEN, HIDDEN),
    ] {
        if f.contains(flag) {
            a |= bit;
        }
    }
    a
}

pub(crate) fn sgr(out: &mut String, s: Style) {
    out.push_str("\x1b[0");
    for (bit, code) in [
        (BOLD, "1"),
        (DIM, "2"),
        (ITALIC, "3"),
        (UNDERLINE, "4"),
        (INVERSE, "7"),
        (HIDDEN, "8"),
        (STRIKE, "9"),
    ] {
        if s.attrs & bit != 0 {
            out.push(';');
            out.push_str(code);
        }
    }
    if s.attrs & UNDERCURL != 0 {
        out.push_str(";4:3");
    }
    let _ = match s.fg {
        Col::Default => Ok(()),
        Col::Idx(i) if i < 8 => write!(out, ";{}", 30 + u16::from(i)),
        Col::Idx(i) if i < 16 => write!(out, ";{}", 90 + u16::from(i) - 8),
        Col::Idx(i) => write!(out, ";38;5;{i}"),
        Col::Rgb(r, g, b) => write!(out, ";38;2;{r};{g};{b}"),
    };
    let _ = match s.bg {
        Col::Default => Ok(()),
        Col::Idx(i) if i < 8 => write!(out, ";{}", 40 + u16::from(i)),
        Col::Idx(i) if i < 16 => write!(out, ";{}", 100 + u16::from(i) - 8),
        Col::Idx(i) => write!(out, ";48;5;{i}"),
        Col::Rgb(r, g, b) => write!(out, ";48;2;{r};{g};{b}"),
    };
    out.push('m');
}
