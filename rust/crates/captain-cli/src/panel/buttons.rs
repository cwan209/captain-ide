//! Clickable buttons: an emoji, a short label and the key that does the same thing. Luke 12/19:
//! too much was key-only. A click sends the button's key through the panel's normal key path, so
//! a button can never skip what the key does (a two-step key stays two clicks), and the key hint
//! stays on the button because a terminal has no hover.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use unicode_width::UnicodeWidthStr;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Button {
    pub emoji: &'static str,
    pub label: String,
    /// The key as shown on the button (`y y`, `⏎`).
    pub hint: &'static str,
    /// The key a click sends.
    pub key: KeyEvent,
    /// Drawn in the warning colour: it answers something that waits (a Needs-you card).
    pub urgent: bool,
    /// The one step that moves things on now: shown in reverse video, ahead of the rest.
    pub primary: bool,
}

impl Button {
    #[must_use]
    pub fn new(
        emoji: &'static str,
        label: impl Into<String>,
        hint: &'static str,
        key: KeyCode,
    ) -> Self {
        Self {
            emoji,
            label: label.into(),
            hint,
            key: KeyEvent::new(key, KeyModifiers::NONE),
            urgent: false,
            primary: false,
        }
    }

    /// A letter key (`y`, `+`, `]`).
    #[must_use]
    pub fn ch(emoji: &'static str, label: impl Into<String>, hint: &'static str, c: char) -> Self {
        Self::new(emoji, label, hint, KeyCode::Char(c))
    }

    #[must_use]
    pub const fn primary(mut self) -> Self {
        self.primary = true;
        self
    }

    #[must_use]
    pub const fn urgent(mut self) -> Self {
        self.urgent = true;
        self
    }

    fn text(&self, labelled: bool) -> String {
        if labelled {
            format!("[{} {} {}]", self.emoji, self.label, self.hint)
        } else {
            format!("[{} {}]", self.emoji, self.hint)
        }
    }
}

/// A row of buttons laid out in `r`, with the column range of each for clicks.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Bar {
    pub buttons: Vec<Button>,
    /// `(from, to, index)`: columns `from..to` on row `y` click `buttons[index]`.
    hits: Vec<(u16, u16, usize)>,
    y: u16,
}

impl Bar {
    /// Lays `buttons` out on one row. When they don't fit with labels, every button drops its
    /// label (emoji + key stays); whatever still does not fit is left off, so put the important
    /// ones first.
    pub fn layout(&mut self, buttons: Vec<Button>, r: Rect) -> Line<'static> {
        self.buttons = buttons;
        self.hits.clear();
        self.y = r.y;
        let width = usize::from(r.width);
        let full: usize = self.buttons.iter().map(|b| b.text(true).width() + 1).sum();
        let labelled = full <= width + 1;
        let mut spans = Vec::new();
        let mut col = 0usize;
        for (i, b) in self.buttons.iter().enumerate() {
            let t = b.text(labelled);
            let w = t.width();
            if col + w > width {
                break;
            }
            let from = r.x + u16::try_from(col).unwrap_or(u16::MAX);
            let to = r.x + u16::try_from(col + w).unwrap_or(u16::MAX);
            self.hits.push((from, to, i));
            // Red only for what waits on the person (Luke 12/20); the main step in reverse video;
            // the rest plain, so the bar does not shout.
            let style = if b.urgent {
                Style::default().fg(Color::Red).add_modifier(Modifier::BOLD)
            } else if b.primary {
                Style::default().add_modifier(Modifier::BOLD | Modifier::REVERSED)
            } else {
                Style::default()
            };
            spans.push(Span::styled(t, style));
            spans.push(Span::raw(" "));
            col += w + 1;
        }
        Line::from(spans)
    }

    /// The key of the button at this cell, if any.
    #[must_use]
    pub fn hit(&self, col: u16, row: u16) -> Option<KeyEvent> {
        if row != self.y {
            return None;
        }
        self.hits
            .iter()
            .find(|(a, b, _)| col >= *a && col < *b)
            .and_then(|(_, _, i)| self.buttons.get(*i))
            .map(|b| b.key)
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.hits.is_empty()
    }

    pub fn clear(&mut self) {
        self.buttons.clear();
        self.hits.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn click_on_a_button_gives_its_key_and_narrow_drops_labels() {
        let mut bar = Bar::default();
        let bs = vec![
            Button::ch("✅", "批准", "y y", 'y'),
            Button::new("🤖", "agent", "⏎", KeyCode::Enter),
        ];
        let line = bar.layout(bs.clone(), Rect::new(2, 5, 80, 1));
        let text: String = line.spans.iter().map(|s| s.content.as_ref()).collect();
        assert!(text.starts_with("[✅ 批准 y y] [🤖 agent ⏎]"), "{text}");
        assert_eq!(bar.hit(2, 5).map(|k| k.code), Some(KeyCode::Char('y')));
        assert_eq!(bar.hit(2, 4), None);
        let second = 2 + u16::try_from("[✅ 批准 y y] ".width()).unwrap_or(0);
        assert_eq!(bar.hit(second, 5).map(|k| k.code), Some(KeyCode::Enter));
        assert_eq!(bar.hit(second - 1, 5), None);

        let line = bar.layout(bs, Rect::new(0, 0, 14, 1));
        let text: String = line.spans.iter().map(|s| s.content.as_ref()).collect();
        assert_eq!(text.trim_end(), "[✅ y y]", "the second no longer fits");
        assert_eq!(bar.hit(12, 0), None);
    }
}
