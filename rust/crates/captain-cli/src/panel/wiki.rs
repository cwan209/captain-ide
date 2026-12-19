//! `capi panel wiki` (`^b w`, §9.5 Wiki row): the wiki's pages, newest change first; `/` searches
//! (Chinese too), Enter reads a page as markdown with its links and a superseded banner, `e` edits
//! its body in `$EDITOR`. Superseded pages stay listed, greyed (§5.6). The window closes on `q`.

mod run;

pub use run::run;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Frame;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};
use serde_json::Value;

use super::sidebar::fit;
use super::task::markdown::render_markdown;
use super::task::plan::md_style;
use crate::output::short_id;

/// One row of the list: a page, or a search hit with its snippet.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Item {
    pub id: String,
    pub title: String,
    pub kind: String,
    pub superseded: bool,
    pub snippet: Option<String>,
}

impl Item {
    #[must_use]
    pub fn of(page: &Value, snippet: Option<String>) -> Self {
        let s = |k: &str| page.get(k).and_then(Value::as_str).unwrap_or("").to_owned();
        Self {
            id: s("id"),
            title: s("title"),
            kind: s("kind"),
            superseded: s("state") == "superseded",
            snippet,
        }
    }
}

/// What a key asks the host to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Act {
    None,
    Quit,
    Open(String),
    Search(String),
    /// Back to the whole list.
    List,
    Edit(String),
}

#[derive(Debug, Default)]
pub struct Wiki {
    pub items: Vec<Item>,
    sel: usize,
    /// Typing a query after `/`.
    typing: bool,
    pub query: String,
    /// The open page: `wiki.show`'s result, and how far it is scrolled.
    pub page: Option<(Value, usize)>,
    pub notice: Option<(String, bool)>,
}

impl Wiki {
    pub fn set(&mut self, items: Vec<Item>) {
        self.items = items;
        self.sel = self.sel.min(self.items.len().saturating_sub(1));
    }

    pub fn open(&mut self, shown: Value) {
        self.page = Some((shown, 0));
    }

    fn current(&self) -> Option<String> {
        match &self.page {
            Some((v, _)) => v
                .pointer("/page/id")
                .and_then(Value::as_str)
                .map(str::to_owned),
            None => self.items.get(self.sel).map(|i| i.id.clone()),
        }
    }

    pub fn key(&mut self, k: &KeyEvent) -> Act {
        if k.code == KeyCode::Char('c') && k.modifiers.contains(KeyModifiers::CONTROL) {
            return Act::Quit;
        }
        if self.typing {
            match k.code {
                KeyCode::Enter => {
                    self.typing = false;
                    return if self.query.trim().is_empty() {
                        Act::List
                    } else {
                        Act::Search(self.query.clone())
                    };
                }
                KeyCode::Esc => {
                    self.typing = false;
                    self.query.clear();
                }
                KeyCode::Backspace => {
                    self.query.pop();
                }
                KeyCode::Char(c) => self.query.push(c),
                _ => {}
            }
            return Act::None;
        }
        if let Some((_, scroll)) = &mut self.page {
            match k.code {
                KeyCode::Up | KeyCode::Char('k') => *scroll = scroll.saturating_sub(1),
                KeyCode::Down | KeyCode::Char('j') => *scroll += 1,
                KeyCode::PageUp => *scroll = scroll.saturating_sub(10),
                KeyCode::PageDown | KeyCode::Char(' ') => *scroll += 10,
                KeyCode::Char('e') => return self.current().map_or(Act::None, Act::Edit),
                KeyCode::Char('q') | KeyCode::Esc | KeyCode::Left => self.page = None,
                _ => {}
            }
            return Act::None;
        }
        match k.code {
            KeyCode::Esc if !self.query.is_empty() => {
                self.query.clear();
                Act::List
            }
            KeyCode::Char('q') | KeyCode::Esc => Act::Quit,
            KeyCode::Up | KeyCode::Char('k') => {
                self.sel = self.sel.saturating_sub(1);
                Act::None
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.sel = (self.sel + 1).min(self.items.len().saturating_sub(1));
                Act::None
            }
            KeyCode::Char('/') => {
                self.typing = true;
                self.query.clear();
                Act::None
            }
            KeyCode::Enter | KeyCode::Right => self.current().map_or(Act::None, Act::Open),
            KeyCode::Char('e') => self.current().map_or(Act::None, Act::Edit),
            _ => Act::None,
        }
    }

    pub fn draw(&self, f: &mut Frame<'_>) {
        let area = f.area();
        let w = area.width.saturating_sub(2) as usize;
        let h = area.height.saturating_sub(2) as usize;
        let (title, mut lines) = match &self.page {
            Some((v, scroll)) => (" Wiki 页面 ".to_owned(), page_lines(v, w, h, *scroll)),
            None => (format!(" Wiki ({}) ", self.items.len()), self.list_lines(w)),
        };
        lines.truncate(h.saturating_sub(2));
        lines.push(Line::raw(""));
        if self.typing {
            lines.push(Line::raw(format!(
                "搜索: {}▏  Enter 搜  Esc 取消",
                self.query
            )));
        } else if let Some((text, error)) = &self.notice {
            let color = if *error { Color::Red } else { Color::Green };
            lines.push(Line::styled(text.clone(), Style::default().fg(color)));
        } else if self.page.is_some() {
            lines.push(Line::styled("↑↓ 滚动  e 用编辑器改  q 返回", dim()));
        } else {
            lines.push(Line::styled(
                "↑↓ 选  Enter 看  / 搜索  e 用编辑器改  q 关",
                dim(),
            ));
        }
        f.render_widget(
            Paragraph::new(lines).block(Block::default().borders(Borders::ALL).title(title)),
            area,
        );
    }

    fn list_lines(&self, w: usize) -> Vec<Line<'static>> {
        let mut lines = Vec::new();
        if !self.query.is_empty() {
            lines.push(Line::styled(format!("搜索「{}」", self.query), dim()));
        }
        if self.items.is_empty() {
            let empty = if self.query.is_empty() {
                "还没有 wiki 页面"
            } else {
                "没找到"
            };
            lines.push(Line::styled(empty, dim()));
        }
        for (i, it) in self.items.iter().enumerate() {
            let mark = if i == self.sel { "▸ " } else { "  " };
            let gone = if it.superseded { "（已取代）" } else { "" };
            let mut style = if it.superseded {
                dim()
            } else {
                Style::default()
            };
            if i == self.sel {
                style = style.add_modifier(Modifier::REVERSED);
            }
            let text = format!("{mark}{:<8} {}{gone}", it.kind, it.title);
            lines.push(Line::styled(fit(&text, w), style));
            if let Some(s) = &it.snippet {
                lines.push(Line::styled(
                    fit(&format!("    {}", crate::wiki::plain_snippet(s)), w),
                    dim(),
                ));
            }
        }
        lines
    }
}

fn dim() -> Style {
    Style::default().fg(Color::DarkGray)
}

fn link_text(l: &Value) -> String {
    let s = |k: &str| l.get(k).and_then(Value::as_str).unwrap_or("");
    let what = match (s("direction"), s("role")) {
        ("out", "source") => "来自",
        ("in", "uses") => "被用于",
        ("out", "supersedes") => "取代了",
        ("in", "supersedes") => "被取代于",
        (_, r) => r,
    };
    let gone = if l.get("deleted").and_then(Value::as_bool) == Some(true) {
        "已删除的"
    } else {
        ""
    };
    let kind = match s("kind") {
        "task" => "任务",
        "wiki" => "页面",
        _ => "产物",
    };
    format!("{what} {gone}{kind} {} {}", short_id(s("id")), s("title"))
}

/// The page: header, superseded banner, links, then the body as markdown, scrolled.
fn page_lines(shown: &Value, width: usize, height: usize, scroll: usize) -> Vec<Line<'static>> {
    let page = shown.get("page").cloned().unwrap_or(Value::Null);
    let s = |k: &str| page.get(k).and_then(Value::as_str).unwrap_or("").to_owned();
    let version = page.get("version").and_then(Value::as_i64).unwrap_or(0);
    let mut head = vec![
        Line::styled(
            fit(&s("title"), width),
            md_style(super::task::markdown::MdStyle::H1),
        ),
        Line::styled(
            fit(
                &format!(
                    "{} · {} · {} · v{version} · {}",
                    short_id(&s("id")),
                    s("kind"),
                    s("author"),
                    s("updatedAt")
                ),
                width,
            ),
            dim(),
        ),
    ];
    if s("state") == "superseded" {
        let text = format!(
            "已被 {} 取代：{}",
            short_id(&s("supersededBy")),
            s("supersededReason")
        );
        head.push(Line::styled(
            fit(&text, width),
            Style::default().fg(Color::Yellow),
        ));
    }
    for link in shown
        .get("links")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        head.push(Line::styled(
            fit(&format!("  {}", link_text(link)), width),
            dim(),
        ));
    }
    head.push(Line::raw(""));
    let body: Vec<Line<'static>> = render_markdown(&without_title(&s("body"), &s("title")), width)
        .into_iter()
        .map(|r| {
            Line::from(
                r.segs
                    .into_iter()
                    .map(|seg| Span::styled(seg.text, md_style(seg.style)))
                    .collect::<Vec<_>>(),
            )
        })
        .collect();
    // Keep the last screenful reachable, never scroll past it.
    let all: Vec<Line<'static>> = head.into_iter().chain(body).collect();
    let max = all.len().saturating_sub(height.saturating_sub(2));
    all.into_iter().skip(scroll.min(max)).collect()
}

#[cfg(test)]
mod tests;

/// The body without a leading `# <title>` line: agents often repeat the title as a heading, and
/// the header already shows it.
pub(crate) fn without_title(body: &str, title: &str) -> String {
    let trimmed = body.trim_start();
    match trimmed.split_once('\n') {
        Some((first, rest)) if first.trim() == format!("# {}", title.trim()) => rest.to_owned(),
        None if trimmed.trim() == format!("# {}", title.trim()) => String::new(),
        _ => body.to_owned(),
    }
}
