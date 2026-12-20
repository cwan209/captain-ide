//! An ask that belongs to no task (a source that broke, a trial's budget) had no task window to
//! answer it in, and the sidebar only said "answer it in Captain" (audit 12/19). ⏎ on its 🙋 row
//! now opens this box at the bottom of the sidebar. A permission (the daemon's "New GitHub
//! repository" ask, #413) is allowed or denied with a key, never answered in words: typed text
//! such as 允许 used to count as a deny.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Color, Style};
use ratatui::text::Line;
use ratatui::widgets::{Block, Borders, Clear, Paragraph, Wrap};

use super::edit;
use super::model::Ask;
use super::task::askview::person_text;

/// The rows the question may take; the rest of the box is the input and its keys.
const QUESTION_ROWS: u16 = 6;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Answer {
    pub ask: String,
    question: String,
    /// `kind: permission`: a/d decide, nothing is typed.
    permission: bool,
    text: String,
    cur: usize,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Step {
    Stay,
    Cancel,
    Send { ask: String, text: String },
    Decide { ask: String, allow: bool },
}

impl Answer {
    #[must_use]
    pub fn new(a: &Ask) -> Self {
        Self {
            ask: a.id.clone(),
            question: person_text(a).unwrap_or_else(|| a.body.clone()),
            permission: a.kind == "permission",
            text: String::new(),
            cur: 0,
        }
    }

    pub fn key(&mut self, k: &KeyEvent) -> Step {
        if self.permission {
            let decide = |allow| Step::Decide {
                ask: self.ask.clone(),
                allow,
            };
            return match k.code {
                KeyCode::Char('a' | 'y') => decide(true),
                KeyCode::Char('d' | 'n') => decide(false),
                KeyCode::Char('c') if k.modifiers.contains(KeyModifiers::CONTROL) => Step::Cancel,
                KeyCode::Esc => Step::Cancel,
                _ => Step::Stay,
            };
        }
        match k.code {
            KeyCode::Esc => Step::Cancel,
            KeyCode::Char('c') if k.modifiers.contains(KeyModifiers::CONTROL) => Step::Cancel,
            KeyCode::Enter if self.text.trim().is_empty() => Step::Stay,
            KeyCode::Enter => Step::Send {
                ask: self.ask.clone(),
                text: self.text.trim().to_owned(),
            },
            _ => {
                edit::key(&mut self.text, &mut self.cur, k);
                Step::Stay
            }
        }
    }

    /// The box over the bottom of `area`: the question, then the input with its cursor.
    pub fn draw(&self, f: &mut Frame<'_>, area: Rect) {
        let height = (QUESTION_ROWS + 4).min(area.height);
        let bx = Rect::new(
            area.x,
            area.bottom().saturating_sub(height),
            area.width,
            height,
        );
        let block = Block::default()
            .borders(Borders::TOP)
            .title(" 回答（不属于任何任务） ")
            .border_style(Style::default().fg(Color::Yellow));
        let inner = block.inner(bx);
        f.render_widget(Clear, bx);
        f.render_widget(block, bx);
        let question = Rect {
            height: inner.height.saturating_sub(2),
            ..inner
        };
        f.render_widget(
            Paragraph::new(self.question.clone()).wrap(Wrap { trim: false }),
            question,
        );
        let y = inner.bottom().saturating_sub(2);
        if self.permission {
            f.render_widget(
                Paragraph::new(vec![
                    Line::styled("a 允许  d 拒绝", Style::default().fg(Color::Yellow)),
                    Line::styled("Esc 取消", Style::default().fg(Color::DarkGray)),
                ]),
                Rect::new(inner.x, y, inner.width, 2),
            );
            return;
        }
        let room = usize::from(inner.width.saturating_sub(2));
        let (shown, at) = edit::view(&self.text, self.cur, room);
        f.render_widget(
            Paragraph::new(vec![
                Line::raw(format!("> {shown}")),
                Line::styled("⏎ 发送  Esc 取消", Style::default().fg(Color::DarkGray)),
            ]),
            Rect::new(inner.x, y, inner.width, 2),
        );
        let x = inner.x + 2 + u16::try_from(at).unwrap_or(0);
        f.set_cursor_position(Position::new(x.min(inner.right().saturating_sub(1)), y));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyEventKind;

    fn k(code: KeyCode) -> KeyEvent {
        KeyEvent {
            kind: KeyEventKind::Press,
            ..KeyEvent::new(code, KeyModifiers::NONE)
        }
    }

    #[test]
    fn typing_then_enter_sends_esc_cancels() {
        let a = Ask {
            id: "a_1".into(),
            body: "数据源 gh 坏了，要不要停掉它？".into(),
            ..Ask::default()
        };
        let mut b = Answer::new(&a);
        assert_eq!(b.key(&k(KeyCode::Enter)), Step::Stay);
        for c in "停掉".chars() {
            b.key(&k(KeyCode::Char(c)));
        }
        assert_eq!(
            b.key(&k(KeyCode::Enter)),
            Step::Send {
                ask: "a_1".into(),
                text: "停掉".into()
            }
        );
        assert_eq!(b.key(&k(KeyCode::Esc)), Step::Cancel);
    }

    #[test]
    fn a_permission_is_decided_with_a_key_not_words() {
        let a = Ask {
            id: "a_2".into(),
            kind: "permission".into(),
            body: "New GitHub repository: Captain made the repository site".into(),
            ..Ask::default()
        };
        let mut b = Answer::new(&a);
        // 允许 typed as text used to become a deny (#413): letters other than a/d do nothing.
        assert_eq!(b.key(&k(KeyCode::Char('允'))), Step::Stay);
        assert_eq!(b.key(&k(KeyCode::Enter)), Step::Stay);
        assert_eq!(
            b.key(&k(KeyCode::Char('a'))),
            Step::Decide {
                ask: "a_2".into(),
                allow: true
            }
        );
        assert_eq!(
            b.key(&k(KeyCode::Char('d'))),
            Step::Decide {
                ask: "a_2".into(),
                allow: false
            }
        );
    }
}
