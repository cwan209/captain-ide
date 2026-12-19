//! Tab 1 of the task page: the root's tree with progress, the selected node's detail under it.

use std::collections::HashSet;

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph, Wrap};
use unicode_width::UnicodeWidthStr;

use super::{Cx, Effect, Mouse, View, dim};
use crate::panel::model::{Node, icon_of};
use crate::panel::sidebar::fit;

#[derive(Debug, Default)]
pub struct TreeView {
    /// Folded nodes: a tree starts open, unlike the sidebar's list of main tasks.
    folded: HashSet<String>,
    /// Row y → node id, from the last draw.
    hits: Vec<(u16, String)>,
    /// The plan review card (T2) on the reviewed node.
    card: super::review::ReviewCard,
}

impl TreeView {
    fn rows<'a>(&self, cx: &Cx<'a>) -> Vec<(usize, &'a Node)> {
        let mut out = Vec::new();
        let mut skip_below: Option<usize> = None;
        for (depth, n) in cx.tree() {
            if let Some(d) = skip_below {
                if depth > d {
                    continue;
                }
                skip_below = None;
            }
            if self.folded.contains(&n.id) {
                skip_below = Some(depth);
            }
            out.push((depth, n));
        }
        out
    }

    fn step(&self, cx: &Cx<'_>, delta: isize) -> Effect {
        let rows = self.rows(cx);
        let cur = rows.iter().position(|(_, n)| n.id == cx.sel).unwrap_or(0);
        let next = cur
            .saturating_add_signed(delta)
            .min(rows.len().saturating_sub(1));
        rows.get(next)
            .map_or(Effect::None, |(_, n)| Effect::Select(n.id.clone()))
    }
}

impl View for TreeView {
    fn title(&self) -> &'static str {
        "任务"
    }

    fn draw(&mut self, f: &mut Frame<'_>, area: Rect, cx: &Cx<'_>) {
        let rows = self.rows(cx);
        // Rows, plus the title line and the bottom border; at most half, so the detail shows.
        let tree_h = u16::try_from(rows.len() + 2)
            .unwrap_or(u16::MAX)
            .min(area.height / 2)
            .max(area.height.min(4));
        let [tree_r, detail_r] =
            Layout::vertical([Constraint::Length(tree_h), Constraint::Min(0)]).areas(area);
        let block = Block::default().borders(Borders::BOTTOM).title(" 树 ");
        let inner = block.inner(tree_r);
        f.render_widget(block, tree_r);
        self.hits.clear();
        let pos = rows.iter().position(|(_, n)| n.id == cx.sel).unwrap_or(0);
        let h = inner.height as usize;
        let top = (pos + 1).saturating_sub(h);
        for (i, (depth, n)) in rows.iter().enumerate().skip(top).take(h) {
            let y = inner.y + u16::try_from(i - top).unwrap_or(0);
            self.hits.push((y, n.id.clone()));
            let sel = n.id == cx.sel;
            let line = node_line(cx, n, *depth, sel, self.folded.contains(&n.id), inner.width);
            let style = if sel {
                Style::default().add_modifier(Modifier::REVERSED)
            } else {
                Style::default()
            };
            f.render_widget(
                Paragraph::new(line).style(style),
                Rect::new(inner.x, y, inner.width, 1),
            );
        }
        if let Some(n) = cx.sel_node() {
            let mut lines = vec![
                Line::styled(
                    format!("{} {}", icon_of(cx.data, n), n.title),
                    Style::default().add_modifier(Modifier::BOLD),
                ),
                Line::styled(format!("{} · {}", n.display_state, n.id), dim()),
            ];
            if let Some(c) = self.card.view(cx) {
                lines.push(Line::raw(""));
                lines.push(Line::styled(
                    c.title,
                    Style::default().add_modifier(Modifier::BOLD),
                ));
                lines.extend(c.lines.into_iter().map(Line::raw));
                lines.push(Line::styled(
                    c.keys,
                    Style::default().fg(ratatui::style::Color::Yellow),
                ));
            }
            if let Some(h) = self.card.option_hint(cx) {
                lines.push(Line::raw(h));
            }
            f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), detail_r);
        }
    }

    fn key(&mut self, k: &KeyEvent, cx: &Cx<'_>) -> Effect {
        if let Some(e) = self.card.key(k, cx) {
            return e;
        }
        match k.code {
            KeyCode::Up | KeyCode::Char('k') => self.step(cx, -1),
            KeyCode::Down | KeyCode::Char('j') => self.step(cx, 1),
            KeyCode::Left | KeyCode::Char('h') => {
                if cx.data.children(cx.sel).next().is_some() && self.folded.insert(cx.sel.into()) {
                    return Effect::None;
                }
                cx.sel_node()
                    .and_then(|n| n.parent_id.clone())
                    .map_or(Effect::None, Effect::Select)
            }
            KeyCode::Right | KeyCode::Char('l') => {
                self.folded.remove(cx.sel);
                Effect::None
            }
            _ => Effect::None,
        }
    }

    fn hints(&self, _cx: &Cx<'_>) -> Vec<String> {
        vec!["↑↓ 选".into(), "←→ 折叠".into()]
    }

    fn changed(&mut self, cx: &Cx<'_>) -> Effect {
        self.card.changed(cx)
    }

    fn reply(
        &mut self,
        tag: &str,
        result: Result<serde_json::Value, captain_protocol::CaptainError>,
        _cx: &Cx<'_>,
    ) -> Effect {
        self.card.reply(tag, result).unwrap_or(Effect::None)
    }

    fn prompted(&mut self, tag: &str, text: String, _cx: &Cx<'_>) -> Effect {
        self.card.prompted(tag, &text).unwrap_or(Effect::None)
    }

    fn mouse(&mut self, m: Mouse, _x: u16, y: u16, cx: &Cx<'_>) -> Effect {
        let hit = self
            .hits
            .iter()
            .find(|(row, _)| *row == y)
            .map(|(_, id)| id.clone());
        match (m, hit) {
            (Mouse::Click | Mouse::Double | Mouse::Right, Some(id)) => Effect::Select(id),
            (Mouse::WheelDown, _) => self.step(cx, 1),
            (Mouse::WheelUp, _) => self.step(cx, -1),
            _ => Effect::None,
        }
    }
}

/// `▸ - 🔄 Title ……… 1/3`, cut to `w` cells with the count kept.
fn node_line(
    cx: &Cx<'_>,
    n: &Node,
    depth: usize,
    sel: bool,
    folded: bool,
    w: u16,
) -> Line<'static> {
    let fold = if cx.data.children(&n.id).next().is_none() {
        " "
    } else if folded {
        "+"
    } else {
        "-"
    };
    let lead = format!(
        "{}{}{fold}{} ",
        if sel { "▸" } else { " " },
        "  ".repeat(depth),
        icon_of(cx.data, n)
    );
    let right = if n.badges.total > 0 {
        format!(" {}/{}", n.badges.done, n.badges.total)
    } else {
        String::new()
    };
    let room = (w as usize).saturating_sub(lead.width() + right.width());
    let title = fit(&n.title, room);
    let pad = room.saturating_sub(title.width());
    Line::from(vec![
        Span::raw(lead),
        Span::raw(title),
        Span::raw(" ".repeat(pad)),
        Span::styled(right, dim()),
    ])
}

#[cfg(test)]
mod tests {
    use super::super::testing::{code, key, screen};
    use super::super::{Page, tests::data};
    use super::*;

    #[test]
    fn tree_lists_the_root_and_children_and_moves() {
        let d = data();
        let mut p = Page::new("t_1".into());
        let out = screen(40, 12, |f| p.draw(f, &d));
        assert!(out.contains("上线个人博客"), "{out}");
        assert!(out.contains("写文章"), "{out}");
        assert!(!out.contains("别的任务"), "{out}");
        assert!(out.contains("↑↓ 选"), "{out}");
        p.key(&key('j'), &d);
        assert_eq!(p.sel(&d), "t_2");
        p.key(&code(KeyCode::Down), &d);
        assert_eq!(p.sel(&d), "t_3");
        p.key(&code(KeyCode::Left), &d);
        assert_eq!(p.sel(&d), "t_1");
        // Fold the root: its children go.
        p.key(&code(KeyCode::Left), &d);
        assert!(!screen(40, 12, |f| p.draw(f, &d)).contains("写文章"));
    }

    #[test]
    fn click_selects_a_row() {
        let d = data();
        let mut p = Page::new("t_1".into());
        let out = screen(40, 12, |f| p.draw(f, &d));
        let Some(y) = out.lines().position(|l| l.contains("配域名")) else {
            panic!("no row: {out}")
        };
        p.mouse(Mouse::Click, 5, u16::try_from(y).unwrap_or(0), &d);
        assert_eq!(p.sel(&d), "t_3");
    }
}
