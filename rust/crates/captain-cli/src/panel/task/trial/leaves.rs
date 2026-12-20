//! On a task with children the trial tab lists its leaf tasks to pick from (Luke 12/20: "选一个
//! 叶子任务，我怎么选？我也看不到啊"): trials run on one leaf (§21.4).

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use super::super::{Cx, Effect, dim};
use super::{TITLE, TrialTab};
use crate::panel::model::{Data, Node, icon_of};

/// The selected node's leaves, depth first, archived ones left out (as the tree shows them).
pub(super) fn leaves<'a>(cx: &Cx<'a>) -> Vec<&'a Node> {
    fn walk<'a>(d: &'a Data, id: &'a str, out: &mut Vec<&'a Node>) {
        for c in d.children(id) {
            if d.children(&c.id).next().is_none() {
                out.push(c);
            } else {
                walk(d, &c.id, out);
            }
        }
    }
    let mut out = Vec::new();
    walk(cx.data, cx.sel, &mut out);
    out
}

impl TrialTab {
    pub(super) fn draw_leaves(&mut self, f: &mut Frame<'_>, area: Rect, cx: &Cx<'_>) {
        let list = leaves(cx);
        self.leaf_cursor = self.leaf_cursor.min(list.len().saturating_sub(1));
        let mut lines = vec![
            Line::styled(
                "试验在单个叶子任务上跑（有子任务的任务组合太多，§21.4）。选一个：",
                dim(),
            ),
            Line::raw(""),
        ];
        for (i, n) in list.iter().enumerate() {
            let y = area.y + u16::try_from(lines.len()).unwrap_or(u16::MAX);
            if y >= area.bottom() {
                break;
            }
            self.hits.push((y, i));
            let on = i == self.leaf_cursor;
            let style = if on {
                Style::default().add_modifier(Modifier::REVERSED | Modifier::BOLD)
            } else {
                Style::default()
            };
            let mark = if on { "▸ " } else { "  " };
            lines.push(Line::from(vec![
                Span::styled(format!("{mark}{} {}", icon_of(cx.data, n), n.title), style),
                Span::styled(format!("  {}", n.model.as_deref().unwrap_or("")), dim()),
            ]));
        }
        if list.is_empty() {
            lines.push(Line::styled("它下面还没有叶子任务。", dim()));
        }
        f.render_widget(Paragraph::new(lines), area);
    }

    /// ↑↓ move, ⏎ opens the leaf's trials, e / p / E launch on it right away.
    pub(super) fn leaves_key(&mut self, k: &KeyEvent, cx: &Cx<'_>) -> Effect {
        let list = leaves(cx);
        match k.code {
            KeyCode::Up | KeyCode::Char('k') => {
                self.leaf_cursor = self.leaf_cursor.saturating_sub(1);
                Effect::None
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.leaf_cursor = (self.leaf_cursor + 1).min(list.len().saturating_sub(1));
                Effect::None
            }
            KeyCode::Enter => self.open_leaf(&list, None),
            KeyCode::Char('e') => self.open_leaf(&list, Some("eval")),
            KeyCode::Char('p') => self.open_leaf(&list, Some("presets")),
            KeyCode::Char('E') => self.open_leaf(&list, Some("custom")),
            _ => Effect::None,
        }
    }

    pub(super) fn click_leaf(&mut self, i: usize, cx: &Cx<'_>, open: bool) -> Effect {
        self.leaf_cursor = i;
        if open {
            return self.open_leaf(&leaves(cx), None);
        }
        Effect::None
    }

    fn open_leaf(&mut self, list: &[&Node], then: Option<&str>) -> Effect {
        let Some(n) = list.get(self.leaf_cursor) else {
            return Effect::None;
        };
        let mut out = vec![Effect::Select(n.id.clone())];
        if let Some(cmd) = then {
            out.push(Effect::Open {
                tab: TITLE,
                cmd: cmd.to_owned(),
            });
        }
        self.leaf_cursor = 0;
        Effect::Many(out)
    }
}
