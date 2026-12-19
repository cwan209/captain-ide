//! The code tab of the task page (#107, TS TUI Links 改动): the selected node's changed files, ⚠ on
//! a file two subtasks touched, ⏳ for a subtask not merged yet. ⏎ on a file shows its diff over the
//! page; ⏎ on an unmerged subtask selects it, and the list follows to its own files (§19.3: select
//! a node ↔ filter the diff).

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use captain_protocol::CaptainError;
use crossterm::event::{KeyCode, KeyEvent};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph, Wrap};
use serde::Deserialize;
use serde_json::{Value, json};
use unicode_width::UnicodeWidthStr;

use super::{Cx, Effect, Mouse, View, dim};
use crate::panel::sidebar::fit;

/// A diff is a few git calls: while agents work, refresh it at most this often.
const STALE: Duration = Duration::from_secs(3);

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct File {
    pub path: String,
    pub status: String,
    pub additions: Option<u64>,
    pub deletions: Option<u64>,
    pub binary: bool,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Pending {
    pub task_id: String,
    pub title: String,
    pub files: Vec<File>,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Overlap {
    pub path: String,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Diff {
    pub task_id: String,
    pub view: String,
    pub files: Vec<File>,
    pub pending: Vec<Pending>,
    pub overlaps: Vec<Overlap>,
    pub patch: Option<String>,
    pub truncated: bool,
    pub note: Option<String>,
}

/// One row of the list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Row {
    File {
        task: String,
        path: String,
        label: String,
        status: String,
    },
    Pending {
        task: String,
        title: String,
        files: usize,
    },
}

fn status_char(s: &str) -> char {
    match s {
        "added" => 'A',
        "modified" => 'M',
        "deleted" => 'D',
        "renamed" => 'R',
        "copied" => 'C',
        "typechange" => 'T',
        _ => '?',
    }
}

/// The rows for a task's diff: its files (⚠ = two subtasks touched it), then unmerged subtasks.
#[must_use]
pub fn rows(d: &Diff) -> Vec<Row> {
    let overlap: HashSet<&str> = d.overlaps.iter().map(|o| o.path.as_str()).collect();
    let mut out: Vec<Row> = d
        .files
        .iter()
        .map(|f| Row::File {
            task: d.task_id.clone(),
            path: f.path.clone(),
            label: format!("{} {}", status_char(&f.status), f.path),
            status: format!(
                "{}{}",
                if f.binary {
                    "二进制".to_owned()
                } else {
                    format!(
                        "+{} −{}",
                        f.additions.unwrap_or(0),
                        f.deletions.unwrap_or(0)
                    )
                },
                if overlap.contains(f.path.as_str()) {
                    " ⚠"
                } else {
                    ""
                }
            ),
        })
        .collect();
    out.extend(d.pending.iter().map(|p| Row::Pending {
        task: p.task_id.clone(),
        title: p.title.clone(),
        files: p.files.len(),
    }));
    out
}

#[derive(Debug, Default)]
pub struct CodeView {
    diffs: HashMap<String, Diff>,
    /// When each task's diff was last asked for.
    asked: HashMap<String, Instant>,
    /// Errors by task (an older daemon without code.*, a no-repo task).
    failed: HashMap<String, String>,
    cursor: usize,
    /// The node the cursor belongs to: another selection starts at the top.
    cursor_of: String,
    /// Row y → row index, from the last draw.
    hits: Vec<(u16, usize)>,
}

impl CodeView {
    fn rows_for(&self, sel: &str) -> Vec<Row> {
        self.diffs.get(sel).map(rows).unwrap_or_default()
    }

    fn fetch(&mut self, task: &str, now: Instant) -> Effect {
        self.asked.insert(task.to_owned(), now);
        Effect::Fetch {
            tag: format!("diff:{task}"),
            method: "code.diff",
            params: json!({"taskId": task}),
        }
    }

    fn open(row: &Row) -> Effect {
        match row {
            Row::File { task, path, .. } => Effect::Fetch {
                tag: format!("patch:{path}"),
                method: "code.diff",
                params: json!({"taskId": task, "path": path}),
            },
            Row::Pending { task, title, .. } => Effect::Many(vec![
                Effect::Select(task.clone()),
                Effect::info(format!("已选中子任务：{title}")),
            ]),
        }
    }

    fn sync_cursor(&mut self, sel: &str) {
        if self.cursor_of != sel {
            sel.clone_into(&mut self.cursor_of);
            self.cursor = 0;
        }
    }
}

impl View for CodeView {
    fn title(&self) -> &'static str {
        "代码"
    }

    fn draw(&mut self, f: &mut Frame<'_>, area: Rect, cx: &Cx<'_>) {
        self.sync_cursor(cx.sel);
        let title = cx.sel_node().map_or(String::new(), |n| n.title.clone());
        let rows = self.rows_for(cx.sel);
        let head = match self.diffs.get(cx.sel) {
            Some(_) => format!(" 改动 {} · {title} ", rows.len()),
            None => format!(" 改动 · {title} "),
        };
        let block = Block::default().borders(Borders::BOTTOM).title(head);
        let inner = block.inner(area);
        f.render_widget(block, area);
        self.hits.clear();
        if let Some(e) = self.failed.get(cx.sel) {
            f.render_widget(
                Paragraph::new(format!("看不了改动：{e}"))
                    .style(dim())
                    .wrap(Wrap { trim: false }),
                inner,
            );
            return;
        }
        let Some(diff) = self.diffs.get(cx.sel) else {
            f.render_widget(Paragraph::new("读取中…").style(dim()), inner);
            return;
        };
        if rows.is_empty() {
            let why = diff
                .note
                .clone()
                .unwrap_or_else(|| "这个节点还没有改动".into());
            f.render_widget(
                Paragraph::new(why).style(dim()).wrap(Wrap { trim: false }),
                inner,
            );
            return;
        }
        let h = inner.height as usize;
        let cur = self.cursor.min(rows.len() - 1);
        let top = (cur + 1).saturating_sub(h);
        for (i, row) in rows.iter().enumerate().skip(top).take(h) {
            let y = inner.y + u16::try_from(i - top).unwrap_or(0);
            self.hits.push((y, i));
            let (label, right) = match row {
                Row::File { label, status, .. } => (label.clone(), status.clone()),
                Row::Pending { title, files, .. } => {
                    (format!("⏳ {title}"), format!("未合并 {files} 个"))
                }
            };
            let lead = if i == cur { "▸ " } else { "  " };
            let w = inner.width as usize;
            let room = w.saturating_sub(lead.width() + right.width() + 1);
            let label = fit(&label, room);
            let pad = room.saturating_sub(label.width()) + 1;
            let style = if i == cur {
                Style::default().add_modifier(Modifier::REVERSED)
            } else {
                Style::default()
            };
            let right_style = if right.contains('⚠') {
                Style::default().fg(Color::Yellow)
            } else {
                dim()
            };
            f.render_widget(
                Paragraph::new(Line::from(vec![
                    Span::raw(lead),
                    Span::raw(label),
                    Span::raw(" ".repeat(pad)),
                    Span::styled(right, right_style),
                ]))
                .style(style),
                Rect::new(inner.x, y, inner.width, 1),
            );
        }
    }

    fn key(&mut self, k: &KeyEvent, cx: &Cx<'_>) -> Effect {
        self.sync_cursor(cx.sel);
        let rows = self.rows_for(cx.sel);
        match k.code {
            KeyCode::Up | KeyCode::Char('k') => self.cursor = self.cursor.saturating_sub(1),
            KeyCode::Down | KeyCode::Char('j') => {
                self.cursor = (self.cursor + 1).min(rows.len().saturating_sub(1));
            }
            KeyCode::Enter => {
                if let Some(row) = rows.get(self.cursor) {
                    return Self::open(row);
                }
            }
            KeyCode::Char('u') => return self.fetch(cx.sel, Instant::now()),
            _ => {}
        }
        Effect::None
    }

    fn hints(&self, cx: &Cx<'_>) -> Vec<String> {
        let mut h = vec!["↑↓ 选文件".into(), "⏎ 看 diff".into(), "u 刷新".into()];
        // The legend only for marks on screen: always shown, it read like a live warning (#264).
        let rows = self.rows_for(cx.sel);
        if rows
            .iter()
            .any(|r| matches!(r, Row::File { status, .. } if status.contains('⚠')))
        {
            h.push("⚠ = 多个子任务改过".into());
        }
        if rows.iter().any(|r| matches!(r, Row::Pending { .. })) {
            h.push("⏳ = 子任务未合并".into());
        }
        h
    }

    fn mouse(&mut self, m: Mouse, _x: u16, y: u16, cx: &Cx<'_>) -> Effect {
        let Some(i) = self.hits.iter().find(|(r, _)| *r == y).map(|(_, i)| *i) else {
            return Effect::None;
        };
        self.cursor = i;
        if m == Mouse::Double
            && let Some(row) = self.rows_for(cx.sel).get(i)
        {
            return Self::open(row);
        }
        Effect::None
    }

    fn changed(&mut self, cx: &Cx<'_>) -> Effect {
        let now = Instant::now();
        let fresh = self
            .asked
            .get(cx.sel)
            .is_some_and(|t| now.duration_since(*t) < STALE);
        if fresh {
            return Effect::None;
        }
        self.fetch(cx.sel, now)
    }

    fn reply(&mut self, tag: &str, result: Result<Value, CaptainError>, _cx: &Cx<'_>) -> Effect {
        if let Some(task) = tag.strip_prefix("diff:") {
            match result.and_then(|v| {
                serde_json::from_value::<Diff>(v).map_err(|e| {
                    CaptainError::new(captain_protocol::ErrorCode::Internal, e.to_string())
                })
            }) {
                Ok(d) => {
                    self.failed.remove(task);
                    self.diffs.insert(task.to_owned(), d);
                }
                Err(e) => {
                    self.failed.insert(task.to_owned(), e.body.message);
                }
            }
            return Effect::None;
        }
        if let Some(path) = tag.strip_prefix("patch:") {
            return match result {
                Ok(v) => {
                    let d: Diff = serde_json::from_value(v).unwrap_or_default();
                    let text = d
                        .patch
                        .unwrap_or_else(|| "（二进制文件，没有文本 diff）".into());
                    Effect::Overlay {
                        title: format!(
                            "diff {path}{}",
                            if d.truncated {
                                " · 太长，已截断"
                            } else {
                                ""
                            }
                        ),
                        lines: text.lines().map(str::to_owned).collect(),
                        diff: true,
                    }
                }
                Err(e) => Effect::error(vec![format!("看不了 diff：{}", e.body.message)]),
            };
        }
        Effect::None
    }
}

#[cfg(test)]
mod tests {
    use super::super::testing::{code, key, screen};
    use super::super::tests::data;
    use super::*;

    fn diff() -> Value {
        json!({
            "taskId": "t_1", "view": "tree", "base": null, "head": null, "patch": null,
            "truncated": false, "note": null,
            "files": [
                {"path": "shared.txt", "oldPath": null, "status": "modified", "additions": 2,
                 "deletions": 0, "binary": false, "tasks": []},
                {"path": "logo.png", "oldPath": null, "status": "added", "additions": null,
                 "deletions": null, "binary": true, "tasks": []}
            ],
            "pending": [{"taskId": "t_3", "title": "配域名", "view": "branch", "files": [
                {"path": "shared.txt", "oldPath": null, "status": "modified", "additions": 1,
                 "deletions": 0, "binary": false, "tasks": []}]}],
            "overlaps": [{"path": "shared.txt", "taskIds": ["t_2", "t_3"]}]
        })
    }

    #[test]
    fn files_of_the_node_then_a_diff_then_an_unmerged_subtask() {
        let d = data();
        let cx = Cx {
            data: &d,
            root: "t_1",
            sel: "t_1",
        };
        let mut v = CodeView::default();
        let Effect::Fetch { tag, method, .. } = v.changed(&cx) else {
            panic!("fetch")
        };
        assert_eq!((tag.as_str(), method), ("diff:t_1", "code.diff"));
        // Asked a moment ago: no second fetch for every event.
        assert_eq!(v.changed(&cx), Effect::None);
        v.reply("diff:t_1", Ok(diff()), &cx);
        let out = screen(60, 8, |f| v.draw(f, f.area(), &cx));
        assert!(out.contains("改动 3"), "{out}");
        assert!(
            out.contains("M shared.txt") && out.contains("+2 −0 ⚠"),
            "{out}"
        );
        assert!(out.contains("二进制"), "{out}");
        assert!(
            out.contains("⏳ 配域名") && out.contains("未合并 1 个"),
            "{out}"
        );
        let Effect::Fetch { tag, params, .. } = v.key(&code(KeyCode::Enter), &cx) else {
            panic!("patch")
        };
        assert_eq!(params, json!({"taskId": "t_1", "path": "shared.txt"}));
        let Effect::Overlay { title, lines, diff } = v.reply(
            &tag,
            Ok(json!({"taskId": "t_1", "patch": "+t_1\n-old", "truncated": false})),
            &cx,
        ) else {
            panic!("overlay")
        };
        assert_eq!(
            (title.as_str(), lines.len(), diff),
            ("diff shared.txt", 2, true)
        );
        v.key(&key('j'), &cx);
        v.key(&key('j'), &cx);
        assert_eq!(
            v.key(&code(KeyCode::Enter), &cx),
            Effect::Many(vec![
                Effect::Select("t_3".into()),
                Effect::info("已选中子任务：配域名")
            ])
        );
    }

    #[test]
    fn a_failed_diff_says_why() {
        let d = data();
        let cx = Cx {
            data: &d,
            root: "t_1",
            sel: "t_1",
        };
        let mut v = CodeView::default();
        v.reply(
            "diff:t_1",
            Err(CaptainError::new(
                captain_protocol::ErrorCode::Validation,
                "no repo",
            )),
            &cx,
        );
        assert!(screen(40, 5, |f| v.draw(f, f.area(), &cx)).contains("看不了改动：no repo"));
    }
}
