//! `capi panel archived` (`^b h`): archived main tasks with their trees. `r` restores one, `D`
//! twice deletes it for good (the first press says what would go). The window closes on `q`.

use std::time::{Duration, Instant};

use captain_client::{CallOptions, Connection, Env};
use captain_protocol::CaptainError;
use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::Frame;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::Line;
use ratatui::widgets::{Block, Borders, Paragraph, Wrap};
use serde_json::{Value, json};

use super::model::Node;
use super::sidebar::{error_lines, fit};
use super::{enter, io_err};
use crate::app::connect;

/// An archived main task: the root and its subtree.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub root: Node,
    pub kids: Vec<Node>,
}

/// What a key asks the host to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Act {
    None,
    Quit,
    Restore(String),
    /// First `D`: a dry run of the delete.
    Preview(String),
    Delete(String),
}

#[derive(Debug, Default)]
pub struct Archived {
    pub entries: Vec<Entry>,
    sel: usize,
    /// Armed for deletion: root id and what a delete would remove.
    armed: Option<(String, String)>,
    pub notice: Option<(String, bool)>,
}

/// Groups `task.tree --include-archived` nodes into archived roots with their subtrees.
#[must_use]
pub fn entries(nodes: &[Node]) -> Vec<Entry> {
    let archived = |id: &str| nodes.iter().any(|n| n.id == id && n.archived_at.is_some());
    let mut out: Vec<Entry> = nodes
        .iter()
        .filter(|n| n.archived_at.is_some() && n.parent_id.as_deref().is_none_or(|p| !archived(p)))
        .map(|r| Entry {
            root: r.clone(),
            kids: Vec::new(),
        })
        .collect();
    for e in &mut out {
        let mut stack = vec![e.root.id.clone()];
        while let Some(cur) = stack.pop() {
            for n in nodes
                .iter()
                .filter(|n| n.parent_id.as_deref() == Some(cur.as_str()))
            {
                e.kids.push(n.clone());
                stack.push(n.id.clone());
            }
        }
    }
    out
}

impl Archived {
    pub fn key(&mut self, k: &KeyEvent) -> Act {
        let cur = self.entries.get(self.sel).map(|e| e.root.id.clone());
        // Esc after the first D only takes the D back; it closes the window only when nothing is
        // armed (#264).
        if k.code == KeyCode::Esc && self.armed.take().is_some() {
            return Act::None;
        }
        if k.code != KeyCode::Char('D') {
            self.armed = None;
        }
        match k.code {
            KeyCode::Char('c') if k.modifiers.contains(KeyModifiers::CONTROL) => Act::Quit,
            KeyCode::Char('q') | KeyCode::Esc => Act::Quit,
            KeyCode::Up | KeyCode::Char('k') => {
                self.sel = self.sel.saturating_sub(1);
                Act::None
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.sel = (self.sel + 1).min(self.entries.len().saturating_sub(1));
                Act::None
            }
            KeyCode::Char('r') => cur.map_or(Act::None, Act::Restore),
            KeyCode::Char('D') => match (cur, &self.armed) {
                (Some(id), Some((armed, _))) if *armed == id => {
                    self.armed = None;
                    Act::Delete(id)
                }
                (Some(id), _) => Act::Preview(id),
                (None, _) => Act::None,
            },
            _ => Act::None,
        }
    }

    pub fn armed_with(&mut self, id: String, summary: String) {
        self.armed = Some((id, summary));
    }

    pub fn set(&mut self, entries: Vec<Entry>) {
        self.entries = entries;
        self.sel = self.sel.min(self.entries.len().saturating_sub(1));
    }

    pub fn draw(&self, f: &mut Frame<'_>) {
        let area = f.area();
        let w = area.width.saturating_sub(2) as usize;
        let mut lines: Vec<Line<'_>> = Vec::new();
        if self.entries.is_empty() {
            lines.push(Line::styled("没有归档的任务", dim()));
        }
        for (i, e) in self.entries.iter().enumerate() {
            let sel = i == self.sel;
            let style = if sel {
                Style::default().add_modifier(Modifier::REVERSED)
            } else {
                Style::default()
            };
            let mark = if sel { "▸ " } else { "  " };
            lines.push(Line::styled(
                fit(&format!("{mark}{}", e.root.title), w),
                style,
            ));
            for k in &e.kids {
                lines.push(Line::styled(fit(&format!("    └ {}", k.title), w), dim()));
            }
        }
        lines.push(Line::raw(""));
        if let Some((_, summary)) = &self.armed {
            lines.push(Line::styled(
                format!("{summary}。再按一次 D 彻底删除，不能恢复"),
                Style::default().fg(Color::Red),
            ));
        } else if let Some((text, error)) = &self.notice {
            lines.push(Line::styled(
                text.clone(),
                Style::default().fg(if *error { Color::Red } else { Color::Green }),
            ));
        }
        lines.push(Line::styled("↑↓ 选  r 恢复  D D 彻底删除  q/Esc 关", dim()));
        f.render_widget(
            Paragraph::new(lines).wrap(Wrap { trim: false }).block(
                Block::default()
                    .borders(Borders::ALL)
                    .title(format!(" 已归档 ({}) ", self.entries.len())),
            ),
            area,
        );
    }
}

fn dim() -> Style {
    Style::default().fg(Color::DarkGray)
}

fn load(conn: &Connection) -> Result<Vec<Entry>, CaptainError> {
    #[derive(serde::Deserialize)]
    struct Tree {
        nodes: Vec<Node>,
    }
    let v = conn.call(
        "task.tree",
        &json!({"depth": 32, "includeArchived": true}),
        &CallOptions::default(),
    )?;
    captain_protocol::Api::get()?.check_result("task.tree", &v)?;
    let t: Tree = serde_json::from_value(v).map_err(|e| {
        CaptainError::new(
            captain_protocol::ErrorCode::Internal,
            format!("task.tree: {e}"),
        )
    })?;
    Ok(entries(&t.nodes))
}

/// `会删掉 2 个任务、1 个 run 和它们的日志` from a `task.delete` dry run.
fn summary(r: &Value) -> String {
    let n = |k: &str| r.get(k).and_then(Value::as_u64).unwrap_or(0);
    format!(
        "会删掉 {} 个任务、{} 个 run 和它们的日志",
        n("tasks"),
        n("runs")
    )
}

pub fn run(env: &Env) -> Result<i32, CaptainError> {
    let conn = connect(env)?;
    let (_guard, mut term) = enter()?;
    let mut a = Archived::default();
    a.set(load(&conn)?);
    let mut loaded = Instant::now();
    loop {
        term.draw(|f| a.draw(f)).map_err(|e| io_err(&e))?;
        if !event::poll(Duration::from_millis(250)).map_err(|e| io_err(&e))? {
            // Archived elsewhere meanwhile (sidebar, Captain): keep the list current.
            if loaded.elapsed() > Duration::from_secs(2) {
                a.set(load(&conn)?);
                loaded = Instant::now();
            }
            continue;
        }
        let Event::Key(k) = event::read().map_err(|e| io_err(&e))? else {
            continue;
        };
        if k.kind == KeyEventKind::Release {
            continue;
        }
        let entries = a.entries.clone();
        let title = |id: &str| {
            entries
                .iter()
                .find(|e| e.root.id == id)
                .map_or(String::new(), |e| e.root.title.clone())
        };
        let done = match a.key(&k) {
            Act::None => continue,
            Act::Quit => return Ok(0),
            Act::Restore(id) => {
                let t = title(&id);
                conn.call(
                    "task.unarchive",
                    &json!({"id": id}),
                    &CallOptions::default(),
                )
                .map(|_| format!("已恢复「{t}」"))
                .map_err(|e| error_lines("恢复", &e).join(" "))
            }
            Act::Preview(id) => {
                let opts = CallOptions {
                    dry_run: true,
                    ..CallOptions::default()
                };
                match conn.call("task.delete", &json!({"id": id}), &opts) {
                    Ok(r) => {
                        a.armed_with(id, summary(&r));
                        continue;
                    }
                    Err(e) => Err(error_lines("删除", &e).join(" ")),
                }
            }
            Act::Delete(id) => {
                let t = title(&id);
                let opts = CallOptions {
                    confirmed: true,
                    ..CallOptions::default()
                };
                conn.call("task.delete", &json!({"id": id, "force": true}), &opts)
                    .map(|_| format!("已彻底删除「{t}」"))
                    .map_err(|e| error_lines("删除", &e).join(" "))
            }
        };
        a.notice = Some(match done {
            Ok(m) => (m, false),
            Err(m) => (m, true),
        });
        a.set(load(&conn)?);
        loaded = Instant::now();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::panel::task::testing::{code, key, screen};

    fn nodes() -> Vec<Node> {
        let n = |id: &str, parent: Option<&str>, title: &str, archived: bool| Node {
            id: id.into(),
            title: title.into(),
            parent_id: parent.map(Into::into),
            archived_at: archived.then(|| "2026-12-19T00:00:00Z".into()),
            ..Node::default()
        };
        vec![
            n("t_1", None, "Keep 任务", false),
            n("t_2", None, "Old 任务", true),
            n("t_3", Some("t_2"), "Old 子任务", true),
        ]
    }

    #[test]
    fn lists_archived_roots_with_their_trees() {
        let mut a = Archived::default();
        a.set(entries(&nodes()));
        let s = screen(50, 10, |f| a.draw(f));
        assert!(s.contains("已归档 (1)"), "{s}");
        assert!(s.contains("▸ Old 任务"), "{s}");
        assert!(s.contains("└ Old 子任务"), "{s}");
        assert!(!s.contains("Keep"), "{s}");
        assert_eq!(a.key(&key('r')), Act::Restore("t_2".into()));
    }

    #[test]
    fn delete_needs_two_presses_in_a_row() {
        let mut a = Archived::default();
        a.set(entries(&nodes()));
        assert_eq!(a.key(&key('D')), Act::Preview("t_2".into()));
        a.armed_with(
            "t_2".into(),
            "会删掉 2 个任务、0 个 run 和它们的日志".into(),
        );
        assert!(screen(120, 10, |f| a.draw(f)).contains("再按一次 D 彻底删除"));
        assert_eq!(a.key(&key('D')), Act::Delete("t_2".into()));
        a.armed_with("t_2".into(), "x".into());
        assert_eq!(a.key(&code(KeyCode::Esc)), Act::None);
        assert_eq!(a.key(&code(KeyCode::Esc)), Act::Quit);
        a.armed_with("t_2".into(), "x".into());
        a.key(&code(KeyCode::Down));
        assert_eq!(a.key(&key('D')), Act::Preview("t_2".into()));
        assert_eq!(a.key(&key('q')), Act::Quit);
    }

    #[test]
    fn empty_says_so() {
        let a = Archived::default();
        assert!(screen(40, 6, |f| a.draw(f)).contains("没有归档的任务"));
    }
}
