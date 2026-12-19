//! Helpers for view tests: a page's screen as text, keys from strings.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::backend::TestBackend;
use ratatui::{Frame, Terminal};
use unicode_width::UnicodeWidthStr;

#[must_use]
pub fn key(c: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)
}

#[must_use]
pub fn code(c: KeyCode) -> KeyEvent {
    KeyEvent::new(c, KeyModifiers::NONE)
}

/// Draws `draw` on a `w`×`h` test terminal and returns the text, wide glyphs counted once.
pub fn screen(w: u16, h: u16, draw: impl FnOnce(&mut Frame<'_>)) -> String {
    let Ok(mut term) = Terminal::new(TestBackend::new(w, h));
    let _ = term.draw(draw);
    let buf = term.backend().buffer().clone();
    (0..h)
        .map(|y| {
            let mut line = String::new();
            let mut x = 0;
            while x < w {
                let sym = buf[(x, y)].symbol();
                line.push_str(sym);
                x += u16::try_from(sym.width().max(1)).unwrap_or(1);
            }
            line.trim_end().to_owned()
        })
        .collect::<Vec<_>>()
        .join("\n")
}
