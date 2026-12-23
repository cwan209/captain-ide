use super::*;

fn screen(cols: u16, rows: u16, bytes: &str) -> Screen {
    let mut s = Screen::new(cols, rows, 100);
    let _ = s.write(bytes.as_bytes());
    s
}

fn texts(f: &Frame, row: usize) -> Vec<(u16, u16, String)> {
    f.lines[row]
        .iter()
        .map(|r| (r.col, r.cells, r.text.clone()))
        .collect()
}

#[test]
fn same_style_cells_join_into_one_run() {
    let f = frame(&screen(10, 2, "abc"), &Palette::default(), false);
    assert_eq!(texts(&f, 0), vec![(0, 10, "abc       ".to_owned())]);
}

#[test]
fn a_tab_is_drawn_as_the_cells_it_skipped() {
    let f = frame(&screen(10, 1, "a\tb"), &Palette::default(), false);
    assert_eq!(texts(&f, 0), vec![(0, 10, "a       b ".to_owned())]);
}

#[test]
fn wide_glyphs_stand_alone_and_cover_two_cells() {
    let f = frame(&screen(8, 1, "a中b😀"), &Palette::default(), false);
    assert_eq!(
        texts(&f, 0),
        vec![
            (0, 1, "a".to_owned()),
            (1, 2, "中".to_owned()),
            (3, 1, "b".to_owned()),
            (4, 2, "😀".to_owned()),
            (6, 2, "  ".to_owned()),
        ]
    );
}

#[test]
fn emoji_clusters_are_one_glyph() {
    let f = frame(&screen(12, 1, "👍🏽🇨🇳x"), &Palette::default(), false);
    let runs = &f.lines[0];
    assert_eq!(runs[0].text, "👍🏽");
    assert!(runs[0].glyph);
    assert_eq!(runs[1].text, "🇨🇳");
    assert_eq!(runs[1].col, runs[0].col + runs[0].cells);
    assert!(runs[2].text.starts_with('x'));
}

#[test]
fn box_drawing_is_its_own_run() {
    let f = frame(&screen(6, 1, "a╭─╮b"), &Palette::default(), false);
    let runs = &f.lines[0];
    assert_eq!(runs[1].text, "╭─╮");
    assert!(runs[1].boxes);
    assert!(!runs[0].boxes && !runs[2].boxes);
}

#[test]
fn colour_change_splits_runs_and_resolves_rgb() {
    let p = Palette::default();
    let f = frame(&screen(6, 1, "a\x1b[31mb\x1b[38;2;1;2;3mc"), &p, false);
    let runs = &f.lines[0];
    assert_eq!(runs[0].style.fg, p.foreground);
    assert_eq!(runs[1].style.fg, p.indexed(1));
    assert_eq!(runs[2].style.fg, Rgb { r: 1, g: 2, b: 3 });
    // Bold red is bright red.
    let f = frame(&screen(4, 1, "\x1b[1;31mx"), &p, false);
    assert_eq!(f.lines[0][0].style.fg, p.indexed(9));
    // Inverse swaps.
    let f = frame(&screen(4, 1, "\x1b[7mx"), &p, false);
    assert_eq!(f.lines[0][0].style.bg, p.foreground);
}

#[test]
fn cursor_cell_breaks_the_run() {
    let f = frame(&screen(6, 1, "abc\x1b[1;2H"), &Palette::default(), true);
    assert_eq!(
        texts(&f, 0),
        vec![
            (0, 1, "a".to_owned()),
            (1, 1, "b".to_owned()),
            (2, 4, "c   ".to_owned()),
        ]
    );
    assert_eq!(f.cursor.map(|c| (c.col, c.row)), Some((1, 0)));
    let hidden = frame(&screen(6, 1, "abc\x1b[?25l"), &Palette::default(), true);
    assert_eq!(hidden.cursor, None);
}

#[test]
fn palette_cube_and_greys() {
    let p = Palette::default();
    assert_eq!(p.indexed(16), Rgb { r: 0, g: 0, b: 0 });
    assert_eq!(
        p.indexed(231),
        Rgb {
            r: 255,
            g: 255,
            b: 255
        }
    );
    assert_eq!(p.indexed(232), Rgb { r: 8, g: 8, b: 8 });
}

#[test]
fn an_emoji_with_vs16_takes_the_blank_cell_after_it() {
    // The grid gives ❤️ one cell; programs that count it as two leave a blank after it.
    let f = frame(
        &screen(10, 1, "a\u{2764}\u{fe0f} b"),
        &Palette::default(),
        false,
    );
    assert_eq!(
        texts(&f, 0)[..3],
        [
            (0, 1, "a".to_owned()),
            (1, 2, "\u{2764}\u{fe0f}".to_owned()),
            (3, 7, "b      ".to_owned())
        ]
    );
    assert!(f.lines[0][1].glyph);
    // No blank after it: it stays in its one cell.
    let f = frame(
        &screen(10, 1, "\u{2764}\u{fe0f}b"),
        &Palette::default(),
        false,
    );
    assert_eq!(texts(&f, 0)[0], (0, 1, "\u{2764}\u{fe0f}".to_owned()));
}

#[test]
fn marks_tint_matches_and_underline_the_link() {
    use alacritty_terminal::index::{Column, Line, Point};
    let p = Palette::default();
    let s = screen(10, 1, "abcdef");
    let at = |c| Point::new(Line(0), Column(c));
    let marks = Marks {
        found: vec![at(0)..=at(1), at(4)..=at(5)],
        current: Some(at(4)..=at(5)),
        link: Some(at(2)..=at(3)),
    };
    let f = frame_marked(&s, &p, false, &marks);
    let runs = &f.lines[0];
    let style_at = |col: u16| {
        runs.iter()
            .find(|r| r.col <= col && col < r.col + r.cells)
            .unwrap()
            .style
    };
    assert_eq!(style_at(0).bg, p.found);
    assert_eq!(style_at(4).bg, p.found_current);
    assert!(style_at(2).underline && !style_at(0).underline);
    assert_eq!(style_at(7).bg, p.background);
}

#[test]
fn wide_emoji_symbols_ask_for_the_emoji_font_and_cjk_does_not() {
    let f = frame(
        &screen(20, 1, "⚡ ✅ 中 😀 ❤\u{fe0f} ─"),
        &Palette::default(),
        false,
    );
    let emoji: Vec<String> = f.lines[0]
        .iter()
        .filter(|r| wants_emoji_font(r))
        .map(|r| r.text.clone())
        .collect();
    assert_eq!(emoji, ["⚡", "✅", "😀", "❤\u{fe0f}"]);
}
