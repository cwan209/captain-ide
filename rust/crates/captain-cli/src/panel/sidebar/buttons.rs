//! The sidebar's buttons (Luke 12/19: too much was key-only): two rows above the key hints, and
//! the task menu's items clickable. A button sends the sidebar's own key, so delete still asks
//! twice.

use std::time::Instant;

use crossterm::event::{KeyCode, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::widgets::Paragraph;

use super::super::buttons::Button;
use super::super::key_of;
use super::{Action, Effect, Sidebar};
use crate::panel::model::Data;

impl Action {
    pub(super) const fn emoji(&self) -> &'static str {
        match self {
            Self::Open => "📂",
            Self::Done => "✅",
            Self::Reopen => "🔓",
            Self::StopRun => "🛑",
            Self::Archive => "📥",
            Self::Delete => "❌",
            Self::ArchiveForce => "💥",
        }
    }
}

impl Sidebar {
    fn button_rows(&self) -> [Vec<Button>; 2] {
        if self.menu.is_some() {
            return [
                vec![
                    Button::new("✅", "执行", "⏎", KeyCode::Enter),
                    Button::new("❌", "关", "Esc", KeyCode::Esc),
                ],
                Vec::new(),
            ];
        }
        [
            vec![
                Button::ch("🆕", "新任务", "n", 'n'),
                Button::new("📂", "打开", "⏎", KeyCode::Enter),
            ],
            vec![
                Button::ch("🧰", "操作", "m", 'm'),
                Button::ch("🙋", "等你", "]", ']'),
            ],
        ]
    }

    /// Rows the buttons take at the bottom: none on a panel too short for the list to keep 3.
    pub(super) fn buttons_height(&self, area: Rect) -> u16 {
        if area.height < 12 {
            return 0;
        }
        let [a, b] = self.button_rows();
        u16::from(!a.is_empty()) + u16::from(!b.is_empty())
    }

    pub(super) fn draw_buttons(&mut self, f: &mut Frame<'_>, r: Rect) {
        let rows = self.button_rows();
        for (i, (bar, buttons)) in self.bars.iter_mut().zip(rows).enumerate() {
            let y = r.y + u16::try_from(i).unwrap_or(0);
            if buttons.is_empty() || y >= r.bottom() {
                bar.clear();
                continue;
            }
            let row = Rect { y, height: 1, ..r };
            let line = bar.layout(buttons, row);
            f.render_widget(Paragraph::new(line), row);
        }
    }

    /// A left click: a button, a menu item (a click on another item only moves to it first, so
    /// delete still takes two clicks on it), or a task row.
    pub fn click_at(&mut self, d: &Data, col: u16, row: u16, now: Instant) -> Effect {
        if let Some(k) = self.bars.iter().find_map(|b| b.hit(col, row)) {
            return key_of(k.code, KeyModifiers::NONE).map_or(Effect::None, |k| self.key(d, &k));
        }
        if let Some(menu) = &mut self.menu {
            let top = self.menu_y + 1;
            let i = usize::from(row.wrapping_sub(top));
            if row >= top && i < menu.items.len() {
                if menu.sel != i {
                    menu.sel = i;
                    menu.armed = false;
                }
                return self.choose(d);
            }
            self.menu = None;
            return Effect::None;
        }
        self.click(d, row, now)
    }

    pub fn mouse(&mut self, d: &Data, m: MouseEvent) -> Effect {
        match m.kind {
            MouseEventKind::Down(MouseButton::Left) => {
                self.click_at(d, m.column, m.row, Instant::now())
            }
            MouseEventKind::Down(MouseButton::Right) => self.right_click_at(d, m.row),
            MouseEventKind::ScrollDown | MouseEventKind::ScrollUp => {
                self.wheel(d, m.kind == MouseEventKind::ScrollDown);
                Effect::None
            }
            _ => Effect::None,
        }
    }

    /// A right click on a task row: select it and open its action menu, as `m` would (Luke 12/20:
    /// right click = the row's actions). Anywhere else it only closes an open menu.
    pub fn right_click_at(&mut self, d: &Data, row: u16) -> Effect {
        self.last_click = None;
        // An armed delete's warning goes with the menu, as on Esc.
        if self.menu.take().is_some_and(|m| m.armed) {
            self.notice = None;
        }
        let Some((_, id)) = self.hits.iter().find(|(y, _)| *y == row).cloned() else {
            return Effect::None;
        };
        self.ask_sel = None;
        self.sel = Some(id);
        self.key(d, &super::Key::Menu)
    }
}

#[cfg(test)]
mod tests {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use unicode_width::UnicodeWidthStr;

    use super::*;
    use crate::panel::model::Node;

    fn data() -> Data {
        Data {
            nodes: vec![Node {
                id: "t_1".into(),
                title: "博客".into(),
                intent: "todo".into(),
                version: 1,
                ..Node::default()
            }],
            loaded: true,
            connected: true,
            ..Data::default()
        }
    }

    fn draw(s: &mut Sidebar, d: &Data) -> Vec<String> {
        let mut term = Terminal::new(TestBackend::new(32, 20)).unwrap_or_else(|_| unreachable!());
        let _ = term.draw(|f| s.draw(f, d));
        let buf = term.backend().buffer().clone();
        (0..20)
            .map(|y| {
                let mut line = String::new();
                let mut x = 0;
                while x < 32 {
                    let sym = buf[(x, y)].symbol();
                    line.push_str(sym);
                    x += u16::try_from(sym.width().max(1)).unwrap_or(1);
                }
                line
            })
            .collect()
    }

    #[test]
    fn buttons_open_new_task_menu_and_delete_takes_two_clicks_on_it() {
        let d = data();
        let mut s = Sidebar::default();
        let rows = draw(&mut s, &d);
        assert!(
            rows[16].starts_with("[🆕 新任务 n] [📂 打开 ⏎]"),
            "{rows:#?}"
        );
        assert!(rows[17].starts_with("[🧰 操作 m] [🙋 等你 ]]"), "{rows:#?}");
        assert_eq!(s.click_at(&d, 1, 16, Instant::now()), Effect::NewTask);
        assert_eq!(s.click_at(&d, 1, 17, Instant::now()), Effect::None);
        let rows = draw(&mut s, &d);
        let del = rows
            .iter()
            .position(|r| r.contains("删除"))
            .and_then(|y| u16::try_from(y).ok())
            .unwrap_or(0);
        assert!(rows[usize::from(del)].contains("❌ 删除"), "{rows:#?}");
        // The first click on 删除 only arms it; the second deletes.
        assert_eq!(s.click_at(&d, 4, del, Instant::now()), Effect::None);
        assert!(
            s.notice
                .as_ref()
                .is_some_and(|n| n.lines[0].contains("再按一次"))
        );
        let _ = draw(&mut s, &d);
        assert!(matches!(
            s.click_at(&d, 4, del, Instant::now()),
            Effect::Call {
                method: "task.delete",
                ..
            }
        ));
        // ❌ 关 closes the menu and the armed warning with it.
        let _ = draw(&mut s, &d);
        s.click_at(&d, 1, 17, Instant::now());
        let _ = draw(&mut s, &d);
        assert_eq!(s.click_at(&d, 4, del, Instant::now()), Effect::None);
        assert!(s.notice.is_some());
        let rows = draw(&mut s, &d);
        let close = rows
            .iter()
            .position(|r| r.contains("[❌ 关 Esc]"))
            .and_then(|y| u16::try_from(y).ok())
            .unwrap_or(0);
        let col = u16::try_from(
            rows[usize::from(close)]
                .find("[❌")
                .map_or(0, |i| rows[usize::from(close)][..i].width()),
        )
        .unwrap_or(0);
        s.click_at(&d, col + 1, close, Instant::now());
        assert!(s.menu.is_none() && s.notice.is_none());
        // A click off the menu closes it.
        s.click_at(&d, 1, 17, Instant::now());
        let _ = draw(&mut s, &d);
        assert_eq!(s.click_at(&d, 30, 0, Instant::now()), Effect::None);
        assert!(s.menu.is_none());
    }

    #[test]
    fn right_click_on_a_row_selects_it_and_opens_its_menu() {
        let mut d = data();
        d.nodes.push(Node {
            id: "t_2".into(),
            title: "旅行".into(),
            intent: "todo".into(),
            version: 1,
            ..Node::default()
        });
        let mut s = Sidebar::default();
        let rows = draw(&mut s, &d);
        let y = rows
            .iter()
            .position(|r| r.contains("旅行"))
            .and_then(|y| u16::try_from(y).ok())
            .unwrap_or(0);
        assert_eq!(s.right_click_at(&d, y), Effect::None);
        assert_eq!(s.sel.as_deref(), Some("t_2"));
        assert!(s.menu.as_ref().is_some_and(|m| m.task == "t_2"));
        // Off any row: the menu closes, the selection stays.
        let _ = draw(&mut s, &d);
        assert_eq!(s.right_click_at(&d, 19), Effect::None);
        assert!(s.menu.is_none());
        assert_eq!(s.sel.as_deref(), Some("t_2"));
    }
}
