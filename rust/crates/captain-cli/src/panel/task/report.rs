//! The 报告 tab of the task page: `task.report` for the selected node and its subtree, drawn by
//! the same renderer as `capi task report` ([`crate::report`]). Which stretches were the model,
//! which were scripts and tools, who waited on whom, what each cost, and the hints.
//!
//! A report reads agents' session logs, so it is not fetched for every event: at most every
//! [`EVERY`] while the daemon's state moves, and again when the tab is shown after it moved.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use captain_protocol::{Api, CaptainError};
use crossterm::event::{KeyCode, KeyEvent};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph, Wrap};
use serde_json::{Value, json};

use super::{Cx, Effect, Mouse, View, dim};
use crate::panel::buttons::Button;
use crate::report::{Report, Tone, render};

/// The shortest time between two reads of the same node's report while events arrive.
const EVERY: Duration = Duration::from_secs(5);

#[derive(Debug, Default)]
pub struct ReportTab {
    reports: HashMap<String, Result<Report, String>>,
    asked: HashMap<String, Instant>,
    /// The (selection, event count, store ready) of the last `changed`: the same again means the
    /// frame is showing this tab, not that the state moved.
    seen: Option<(String, u64, bool)>,
    /// The state moved since the shown node's report was read.
    stale: bool,
    scroll: HashMap<String, usize>,
    /// Lines and height of the last draw, to keep scrolling inside the report.
    lines: usize,
    height: usize,
}

fn style(t: Tone) -> Style {
    match t {
        Tone::Plain => Style::default(),
        Tone::Head => Style::default().add_modifier(Modifier::BOLD),
        Tone::Dim | Tone::Idle => dim(),
        Tone::Llm => Style::default().fg(Color::Magenta),
        Tone::Tool => Style::default().fg(Color::Cyan),
        Tone::Subagent => Style::default().fg(Color::Blue),
        // A failed tool call is history, not a call to act: yellow, never red (Luke 12/20).
        Tone::Wait | Tone::Warn | Tone::Bad => Style::default().fg(Color::Yellow),
        // Not green: green means succeeded.
        Tone::Captain => Style::default().fg(Color::LightBlue),
    }
}

/// Plan checks of the node's subtree, apart from the work: they read the split before anything
/// runs, so they are not in the report's times and shares (Luke 12/20: "还没开始就有报告").
fn plan_phase(cx: &Cx<'_>) -> Vec<Line<'static>> {
    let mut ids: std::collections::HashSet<&str> = std::collections::HashSet::new();
    let mut stack = vec![cx.sel];
    while let Some(id) = stack.pop() {
        if ids.insert(id) {
            stack.extend(cx.data.children(id).map(|c| c.id.as_str()));
        }
    }
    let mut checks: Vec<_> = cx
        .data
        .runs
        .values()
        .filter(|r| r.purpose.as_deref() == Some("plan_check"))
        .filter(|r| r.task_id.as_deref().is_some_and(|t| ids.contains(t)))
        .collect();
    if checks.is_empty() {
        return Vec::new();
    }
    checks.sort_by(|a, b| a.id.cmp(&b.id));
    let mut out = vec![
        Line::raw(""),
        Line::from(vec![
            Span::styled("计划阶段", Style::default().add_modifier(Modifier::BOLD)),
            Span::styled("  不算进上面的时间和占比；意见在 2 plan 页的评论里", dim()),
        ]),
    ];
    for r in checks {
        let state = if r.ended_at.is_some() {
            "已结束"
        } else {
            r.state.as_str()
        };
        out.push(Line::from(vec![
            Span::raw("  🔍 计划检查  "),
            Span::styled(format!("{} · {} · {state}", r.id, r.model), dim()),
        ]));
    }
    out
}

impl ReportTab {
    fn fetch(&mut self, task: &str) -> Effect {
        self.asked.insert(task.to_owned(), Instant::now());
        self.stale = false;
        Effect::Fetch {
            tag: format!("report:{task}"),
            method: "task.report",
            params: json!({"id": task}),
        }
    }

    fn scroll_by(&mut self, sel: &str, by: isize) {
        let max = self.lines.saturating_sub(self.height);
        let s = self.scroll.entry(sel.to_owned()).or_default();
        *s = s.saturating_add_signed(by).min(max);
    }
}

impl View for ReportTab {
    fn title(&self) -> &'static str {
        "报告"
    }

    fn draw(&mut self, f: &mut Frame<'_>, area: Rect, cx: &Cx<'_>) {
        let title = cx.sel_node().map_or(String::new(), |n| n.title.clone());
        let block = Block::default()
            .borders(Borders::BOTTOM)
            .title(format!(" 报告 · {title} "));
        let inner = block.inner(area);
        f.render_widget(block, area);
        self.height = inner.height as usize;
        let report = match self.reports.get(cx.sel) {
            None => {
                self.lines = 0;
                f.render_widget(Paragraph::new("读取中…").style(dim()), inner);
                return;
            }
            Some(Err(e)) => {
                self.lines = 0;
                f.render_widget(
                    Paragraph::new(format!("看不了报告：{e}"))
                        .style(dim())
                        .wrap(Wrap { trim: false }),
                    inner,
                );
                return;
            }
            Some(Ok(r)) => r,
        };
        let mut lines: Vec<Line<'static>> = render(report, inner.width as usize, true)
            .into_iter()
            .map(|l| {
                Line::from(
                    l.into_iter()
                        .map(|p| Span::styled(p.text, style(p.tone)))
                        .collect::<Vec<_>>(),
                )
            })
            .collect();
        lines.extend(plan_phase(cx));
        self.lines = lines.len();
        let max = self.lines.saturating_sub(self.height);
        let top = self.scroll.get(cx.sel).copied().unwrap_or(0).min(max);
        let shown: Vec<Line<'static>> = lines.into_iter().skip(top).take(self.height).collect();
        f.render_widget(Paragraph::new(shown), inner);
    }

    fn key(&mut self, k: &KeyEvent, cx: &Cx<'_>) -> Effect {
        let page = isize::try_from(self.height.max(1)).unwrap_or(1);
        match k.code {
            KeyCode::Down | KeyCode::Char('j') => self.scroll_by(cx.sel, 1),
            KeyCode::Up | KeyCode::Char('k') => self.scroll_by(cx.sel, -1),
            KeyCode::PageDown | KeyCode::Char(' ') => self.scroll_by(cx.sel, page),
            KeyCode::PageUp => self.scroll_by(cx.sel, -page),
            KeyCode::Home | KeyCode::Char('g') => {
                self.scroll.insert(cx.sel.to_owned(), 0);
            }
            KeyCode::End | KeyCode::Char('G') => self.scroll_by(cx.sel, isize::MAX),
            KeyCode::Char('u') => return self.fetch(cx.sel),
            _ => {}
        }
        Effect::None
    }

    fn hints(&self, _cx: &Cx<'_>) -> Vec<String> {
        vec![
            "↑↓ 滚动".into(),
            "u 刷新".into(),
            "🧠 LLM 🔧 工具 🤖 子 agent ✋ 等人 💤 空闲".into(),
        ]
    }

    fn buttons(&self, _cx: &Cx<'_>) -> Vec<Button> {
        vec![Button::ch("🔄", "刷新", "u", 'u')]
    }

    fn mouse(&mut self, m: Mouse, _x: u16, _y: u16, cx: &Cx<'_>) -> Effect {
        match m {
            Mouse::WheelDown => self.scroll_by(cx.sel, 3),
            Mouse::WheelUp => self.scroll_by(cx.sel, -3),
            _ => {}
        }
        Effect::None
    }

    fn changed(&mut self, cx: &Cx<'_>) -> Effect {
        let ready = cx.data.loaded && cx.data.connected;
        let now = (
            cx.sel.to_owned(),
            cx.data.bumps.values().sum::<u64>(),
            ready,
        );
        let shown = self.seen.as_ref() == Some(&now);
        self.seen = Some(now);
        // Reads fail before the page's store connects.
        if !ready {
            return Effect::None;
        }
        let never = !self.reports.contains_key(cx.sel) && !self.asked.contains_key(cx.sel);
        if never || (shown && self.stale) {
            return self.fetch(cx.sel);
        }
        if !shown {
            self.stale = true;
            let due = self.asked.get(cx.sel).is_none_or(|t| t.elapsed() >= EVERY);
            if due {
                return self.fetch(cx.sel);
            }
        }
        Effect::None
    }

    fn reply(&mut self, tag: &str, result: Result<Value, CaptainError>, _cx: &Cx<'_>) -> Effect {
        let Some(task) = tag.strip_prefix("report:") else {
            return Effect::None;
        };
        let parsed = result
            .and_then(|v| {
                Api::get()?.check_result("task.report", &v)?;
                Ok(v)
            })
            .map_err(|e| e.body.message)
            .and_then(|v| Report::parse(&v));
        // A failed refresh keeps the report already shown.
        if parsed.is_ok() || !matches!(self.reports.get(task), Some(Ok(_))) {
            self.reports.insert(task.to_owned(), parsed);
        }
        Effect::None
    }
}

#[cfg(test)]
mod tests {
    use super::super::testing::{key, screen};
    use super::super::tests::data;
    use super::*;
    use crate::report::fixtures;

    #[test]
    fn fetches_the_selected_node_then_draws_it_and_scrolls() {
        let mut d = data();
        d.loaded = true;
        d.connected = true;
        let cx = Cx {
            data: &d,
            root: "t_1",
            sel: "t_1",
        };
        let mut v = ReportTab::default();
        let Effect::Fetch {
            tag,
            method,
            params,
        } = v.changed(&cx)
        else {
            panic!("fetch")
        };
        assert_eq!(
            (tag.as_str(), method, params),
            ("report:t_1", "task.report", json!({"id": "t_1"}))
        );
        // Shown again with nothing new: no second read.
        assert_eq!(v.changed(&cx), Effect::None);
        v.reply("report:t_1", Ok(fixtures::report()), &cx);
        let out = screen(100, 12, |f| v.draw(f, f.area(), &cx));
        assert!(out.contains("📊 给首页加暗色模式"), "{out}");
        assert!(out.contains("LLM 54%"), "{out}");
        v.key(&key('G'), &cx);
        let out = screen(100, 12, |f| v.draw(f, f.area(), &cx));
        assert!(out.contains("可以优化的地方"), "{out}");
        assert!(!out.contains("📊"), "{out}");
        v.key(&key('g'), &cx);
        assert!(screen(100, 12, |f| v.draw(f, f.area(), &cx)).contains("📊"));
    }

    #[test]
    fn events_refetch_at_most_every_few_seconds_and_on_show() {
        let mut d = data();
        d.loaded = true;
        d.connected = true;
        let mut v = ReportTab::default();
        {
            let cx = Cx {
                data: &d,
                root: "t_1",
                sel: "t_1",
            };
            assert!(matches!(v.changed(&cx), Effect::Fetch { .. }));
            v.reply("report:t_1", Ok(fixtures::report()), &cx);
        }
        d.bumps.insert("run".into(), 7);
        let cx = Cx {
            data: &d,
            root: "t_1",
            sel: "t_1",
        };
        // Just read: the event only marks it stale.
        assert_eq!(v.changed(&cx), Effect::None);
        // The tab is shown (same state again): read now.
        assert!(matches!(v.changed(&cx), Effect::Fetch { .. }));
        assert_eq!(v.changed(&cx), Effect::None);
    }

    #[test]
    fn waits_for_the_store_and_says_why_a_report_failed() {
        let d = data();
        let cx = Cx {
            data: &d,
            root: "t_1",
            sel: "t_1",
        };
        let mut v = ReportTab::default();
        if !(d.loaded && d.connected) {
            assert_eq!(v.changed(&cx), Effect::None);
        }
        v.reply(
            "report:t_1",
            Err(CaptainError::new(
                captain_protocol::ErrorCode::Internal,
                "task.report is not built yet",
            )),
            &cx,
        );
        let out = screen(60, 5, |f| v.draw(f, f.area(), &cx));
        assert!(
            out.contains("看不了报告：task.report is not built yet"),
            "{out}"
        );
    }
}
