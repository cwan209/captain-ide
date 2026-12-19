//! The tree tab as a [`View`]: draw, keys, hints, mouse and replies.

use captain_protocol::CaptainError;
use crossterm::event::{KeyCode, KeyEvent};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::Line;
use ratatui::widgets::{Block, Borders, Paragraph};
use serde_json::Value;

use super::super::{Cx, Effect, Mouse, View};
use super::TreeView;
use super::diagram::MIN_BOX_W;
use super::draw::{detail_lines, draw_menu, node_line};
use crate::panel::buttons::Button;
use crate::panel::task::ship::Link;
use crate::panel::wrap::{wrap_line, wrap_lines};

impl TreeView {
    /// 「发布 …」 under the root's title and meta: what shipping the finished tree did.
    fn ship_line(&self, root: &str, lines: &mut Vec<Line<'static>>) {
        if let Some((text, bad)) = self.shipped.of(root) {
            let at = lines.len().min(2);
            lines.insert(
                at,
                Line::styled(
                    format!("发布 {text}"),
                    Style::default().fg(if *bad { Color::Yellow } else { Color::Green }),
                ),
            );
        }
    }
}

impl View for TreeView {
    fn title(&self) -> &'static str {
        "任务"
    }

    fn idle(&self) -> bool {
        self.menu.is_none() && self.mark.is_none() && !self.asks.typing()
    }

    fn disarm(&mut self) {
        self.armed = None;
        if let Some(m) = &mut self.menu {
            m.armed = None;
        }
        self.card.disarm();
        self.asks.disarm();
    }

    fn draw(&mut self, f: &mut Frame<'_>, area: Rect, cx: &Cx<'_>) {
        let rows = self.rows(cx);
        let graph = self.graph && area.width >= MIN_BOX_W;
        let tree_h = tree_height(graph, &rows, area);
        let [tree_r, detail_r] =
            Layout::vertical([Constraint::Length(tree_h), Constraint::Min(0)]).areas(area);
        let title = match &self.mark {
            Some(m) => format!(
                " 树 · 📌 {} ",
                cx.data.node(&m.id).map_or("?", |n| n.title.as_str())
            ),
            None if graph => " 树 · 图 ".into(),
            None => " 树 ".into(),
        };
        let block = Block::default().borders(Borders::BOTTOM).title(title);
        let inner = block.inner(tree_r);
        f.render_widget(block, tree_r);
        self.hits.clear();
        if graph {
            self.draw_graph(f, tree_r, inner, cx, &rows);
        }
        let pos = rows.iter().position(|(_, n)| n.id == cx.sel).unwrap_or(0);
        let h = inner.height as usize;
        let top = (pos + 1).saturating_sub(h);
        let listed = if graph { 0 } else { h };
        for (i, (depth, n)) in rows.iter().enumerate().skip(top).take(listed) {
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
        let card = self.asks.draw_cx(f, detail_r, cx);
        let detail_r = Rect {
            y: detail_r.y + card,
            height: detail_r.height.saturating_sub(card),
            ..detail_r
        };
        if let Some(n) = cx.sel_node() {
            let mut lines = detail_lines(cx.data, n);
            if n.parent_id.is_none() {
                self.ship_line(&n.id, &mut lines);
            }
            for l in self.shipped.links(&n.id) {
                lines.push(match l {
                    Link::Pr(url) => {
                        Line::styled(format!("PR {url}"), Style::default().fg(Color::Cyan))
                    }
                    Link::Evidence(e) => Line::raw(format!("证据 {e}")),
                });
            }
            self.review_card(cx, &mut lines, usize::from(detail_r.width));
            let lines = wrap_lines(&lines, usize::from(detail_r.width));
            f.render_widget(Paragraph::new(lines), detail_r);
        }
        if let Some(menu) = &mut self.menu {
            // Items follow the node as it changes (a run starts, a task is marked done) while
            // the menu is open, so what is offered is what can be done now.
            if let Some(n) = cx.data.node(&menu.task) {
                let items = Self::items(cx.data, n);
                if items != menu.items {
                    let cur = menu.items.get(menu.sel).copied();
                    menu.sel = cur
                        .and_then(|c| items.iter().position(|i| *i == c))
                        .unwrap_or(0);
                    // A second ⏎ confirms what the first one said or less: a run that has
                    // ended since (a verifier finishing) keeps it, one that started does not.
                    let still = menu.armed.is_some_and(|a| {
                        items.contains(&a)
                            && menu.armed_text.as_ref().is_some_and(|said| {
                                *said == Self::consequence(cx.data, n, a)
                                    || Self::live_in(cx.data, n, a) == 0
                            })
                    });
                    if !still {
                        menu.armed = None;
                        menu.armed_text = None;
                    }
                    menu.items = items;
                }
                menu.parent = cx.data.children(&n.id).next().is_some();
            }
            let at = self
                .hits
                .iter()
                .find(|(_, id)| *id == menu.task)
                .map(|(y, _)| *y + 1)
                .or_else(|| graph.then(|| self.diagram.below(&menu.task)).flatten())
                .unwrap_or(area.y);
            draw_menu(f, menu, area, at);
        }
    }

    fn key(&mut self, k: &KeyEvent, cx: &Cx<'_>) -> Effect {
        if self.menu.is_some() {
            return self.menu_key(k, cx);
        }
        if let Some(e) = self.card.key(k, cx) {
            return e;
        }
        if let Some(e) = self.asks.key_cx(k, cx) {
            return e;
        }
        if k.code == KeyCode::Char('v') {
            self.graph = !self.graph;
            return Effect::None;
        }
        if self.graph
            && let Some(e) = self.graph_key(k, cx)
        {
            return e;
        }
        self.node_key(k, cx)
    }

    fn hints(&self, cx: &Cx<'_>) -> Vec<String> {
        if self.menu.is_some() {
            return vec!["↑↓ 选".into(), "⏎ 执行".into(), "Esc 关".into()];
        }
        let mut out: Vec<String> = Vec::new();
        // First, so a narrow page does not cut it off (#248).
        if cx.sel_node().is_some_and(|n| n.phase == "draft") {
            out.push("2 计划页 y×2 批准".into());
        }
        out.extend(
            [
                "↑↓ 选",
                "v 图/列表",
                "m 操作",
                "⏎ agent",
                "+ 子任务",
                "s/o/E 大小/模型/effort",
                "M 移动",
                "b 依赖",
                "d d 删",
                "i 发消息",
                "] 下一件",
                "} 下一棵树",
            ]
            .map(String::from),
        );
        if cx.sel_node().is_some_and(|n| n.phase != "draft") {
            out.push("t t 验收".into());
        }
        out
    }

    fn buttons(&self, cx: &Cx<'_>) -> Vec<Button> {
        self.button_list(cx)
    }

    fn mouse(&mut self, m: Mouse, x: u16, y: u16, cx: &Cx<'_>) -> Effect {
        if let Some(menu) = &mut self.menu {
            let at = ratatui::layout::Position::new(x, y);
            let hit = menu
                .hits
                .iter()
                .find(|(r, _)| r.contains(at))
                .map(|(_, i)| *i);
            return match (m, hit) {
                (Mouse::Click | Mouse::Double, Some(i)) => {
                    if menu.sel != i {
                        menu.sel = i;
                        menu.armed = None;
                    }
                    self.choose(cx)
                }
                (Mouse::Click | Mouse::Right, None) => {
                    self.menu = None;
                    Effect::None
                }
                _ => Effect::None,
            };
        }
        let hit = if self.graph {
            self.diagram.hit(x, y)
        } else {
            self.hits
                .iter()
                .find(|(row, _)| *row == y)
                .map(|(_, id)| id.clone())
        };
        match (m, hit) {
            (Mouse::Click, Some(id)) => Effect::Select(id),
            (Mouse::Double, Some(id)) => Effect::Many(vec![Effect::Select(id), Effect::FocusAgent]),
            (Mouse::Right, Some(id)) => {
                self.open_menu(cx.data, &id);
                Effect::Select(id)
            }
            (Mouse::WheelDown, _) => self.step(cx, 1),
            (Mouse::WheelUp, _) => self.step(cx, -1),
            _ => Effect::None,
        }
    }

    fn changed(&mut self, cx: &Cx<'_>) -> Effect {
        let tasks = cx.data.bumps.get("task").copied().unwrap_or(0);
        Effect::Many(vec![
            self.card.changed(cx),
            self.shipped.changed(cx.root, tasks),
            // PRs and evidence of the selected node (TS T1 Links panel, audit 12/19).
            self.shipped.changed(cx.sel, tasks),
        ])
    }

    fn reply(&mut self, tag: &str, r: Result<Value, CaptainError>, cx: &Cx<'_>) -> Effect {
        if tag.starts_with("ship:") {
            return self.shipped.reply(tag, r).unwrap_or(Effect::None);
        }
        if let Some(e) = self.card.reply(tag, r.clone()) {
            return e;
        }
        self.answer(tag, r, cx)
    }

    fn typing(&self) -> bool {
        self.asks.typing()
    }

    fn prompted(&mut self, tag: &str, text: String, cx: &Cx<'_>) -> Effect {
        if let Some(e) = self.card.prompted(tag, &text) {
            return e;
        }
        self.answer_prompt(tag, &text, cx)
    }
}

impl TreeView {
    /// The review card goes under the title and meta, above the brief it is about.
    fn review_card(&self, cx: &Cx<'_>, lines: &mut Vec<Line<'static>>, w: usize) {
        if let Some(c) = self.card.view(cx) {
            let at = lines.len().min(2);
            let mut card = vec![
                Line::raw(""),
                Line::styled(
                    format!("┌ {}", c.title),
                    Style::default()
                        .fg(Color::Yellow)
                        .add_modifier(Modifier::BOLD),
                ),
            ];
            card.extend(
                c.lines
                    .into_iter()
                    .flat_map(|l| wrap_line(&Line::raw(format!("│ {l}")), w, 2, "│ ")),
            );
            card.push(Line::styled(
                format!("└ {}", c.keys),
                Style::default().fg(Color::Yellow),
            ));
            lines.splice(at..at, card);
        }
    }
}

/// Four rows a leaf: a parent shares its first child's band.
fn diagram_height(rows: &[(usize, &crate::panel::model::Node)]) -> usize {
    let leaves = rows
        .iter()
        .enumerate()
        .filter(|(i, (d, _))| rows.get(i + 1).is_none_or(|(n, _)| n <= d))
        .count();
    leaves * 4
}

impl TreeView {
    /// Arrows move as the boxes lie: ↑↓ within a column, ← to the parent, → to the first child.
    fn graph_key(&mut self, k: &KeyEvent, cx: &Cx<'_>) -> Option<Effect> {
        let sel = cx.sel;
        Some(match k.code {
            KeyCode::Up | KeyCode::Char('k') => self
                .diagram
                .vertical(sel, true)
                .map_or_else(|| self.step(cx, -1), Effect::Select),
            KeyCode::Down | KeyCode::Char('j') => self
                .diagram
                .vertical(sel, false)
                .map_or_else(|| self.step(cx, 1), Effect::Select),
            KeyCode::Left | KeyCode::Char('h') => cx
                .sel_node()
                .and_then(|n| n.parent_id.clone())
                .map_or(Effect::None, Effect::Select),
            KeyCode::Right | KeyCode::Char('l') => {
                self.folded.remove(sel);
                cx.data
                    .children(sel)
                    .next()
                    .map_or(Effect::None, |c| Effect::Select(c.id.clone()))
            }
            _ => return None,
        })
    }
}

/// Rows, plus the title line and the bottom border; at most half, so the detail shows. Boxes
/// take four rows a leaf: the diagram may have all but a quarter.
fn tree_height(graph: bool, rows: &[(usize, &crate::panel::model::Node)], area: Rect) -> u16 {
    let (want, cap) = if graph {
        (
            diagram_height(rows),
            area.height.saturating_sub((area.height / 4).max(6)),
        )
    } else {
        (rows.len(), area.height / 2)
    };
    u16::try_from(want + 2)
        .unwrap_or(u16::MAX)
        .min(cap)
        .max(area.height.min(4))
}

impl TreeView {
    fn draw_graph(
        &mut self,
        f: &mut Frame<'_>,
        tree_r: Rect,
        inner: Rect,
        cx: &Cx<'_>,
        rows: &[(usize, &crate::panel::model::Node)],
    ) {
        let folded = |id: &str| self.folded.contains(id);
        self.diagram.draw(f, inner, cx, rows, &folded);
        // Which way there is more to see, at the title line's right end.
        let more = self.diagram.more(inner);
        if !more.is_empty() {
            let w = u16::try_from(more.chars().count()).unwrap_or(0);
            let x = tree_r.right().saturating_sub(w + 1).max(tree_r.x);
            f.render_widget(
                Paragraph::new(more).style(Style::default().fg(Color::DarkGray)),
                Rect::new(x, tree_r.y, w.min(tree_r.width), 1),
            );
        }
    }
}
