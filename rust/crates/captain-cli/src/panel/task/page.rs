//! The page's key and mouse routing, effects, and drawing.

use captain_protocol::CaptainError;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Position, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Wrap};
use serde_json::Value;
use unicode_width::UnicodeWidthStr;

use super::super::buttons::{Bar, Button};
use super::super::model::{Data, icon_of};
use super::super::sidebar::fit;
use super::{
    Cx, Effect, Mouse, Out, Overlay, PROMPT_ROWS, Page, Prompt, View, default_views, dim,
    draw_overlay, notice_paragraph, progress_text,
};
use crate::panel::edit;

impl Page {
    #[must_use]
    pub fn new(root: String) -> Self {
        Self::with_views(root, default_views())
    }

    /// Starts with `node` selected (a page opened to show one node, say by `]` from another tree).
    pub fn select(&mut self, node: Option<String>) {
        self.sel = node;
    }

    #[must_use]
    pub fn with_views(root: String, views: Vec<Box<dyn View>>) -> Self {
        Self {
            root,
            tab: 0,
            sel: None,
            views,
            notice: None,
            prompt: None,
            overlay: None,
            tab_hits: Vec::new(),
            home_hit: (0, 0),
            body: Rect::default(),
            bar: Bar::default(),
        }
    }

    /// The selected node, falling back to the root when the selection left the tree.
    #[must_use]
    pub fn sel<'a>(&'a self, d: &Data) -> &'a str {
        match &self.sel {
            Some(s) if d.node(s).is_some() && d.root_of(s) == self.root => s,
            _ => &self.root,
        }
    }

    /// What the agent pane shows: the shown tab's run if it names one, else the selected node.
    #[must_use]
    pub fn pointer(&self, d: &Data) -> String {
        let sel = self.sel(d);
        let cx = Cx {
            data: d,
            root: &self.root,
            sel,
        };
        self.views
            .get(self.tab)
            .and_then(|v| v.agent_run(&cx))
            .unwrap_or_else(|| sel.to_owned())
    }

    /// Lets the current view act on new state (and every view, so each tab is ready when shown).
    pub fn changed(&mut self, d: &Data) -> Vec<Out> {
        if crate::panel::sidebar::stale_offline(self.notice.as_ref(), d) {
            self.notice = None;
        }
        let sel = self.sel(d).to_owned();
        let cx = Cx {
            data: d,
            root: &self.root,
            sel: &sel,
        };
        let effects: Vec<(usize, Effect)> = self
            .views
            .iter_mut()
            .enumerate()
            .map(|(i, v)| (i, v.changed(&cx)))
            .collect();
        let mut out = Vec::new();
        for (i, e) in effects {
            self.apply(i, e, d, &mut out);
        }
        out
    }

    pub fn key(&mut self, k: &KeyEvent, d: &Data) -> Vec<Out> {
        let mut out = Vec::new();
        if k.code == KeyCode::Char('c') && k.modifiers.contains(KeyModifiers::CONTROL) {
            return vec![Out::Quit];
        }
        if let Some(p) = &mut self.prompt {
            match k.code {
                KeyCode::Esc => self.prompt = None,
                // ⌥⏎ (or ^J) keeps a line break in multi-line fields; it is saved as one.
                KeyCode::Enter if k.modifiers.contains(KeyModifiers::ALT) => {
                    edit::insert(&mut p.text, &mut p.cur, " ⏎ ");
                }
                KeyCode::Char('j') if k.modifiers.contains(KeyModifiers::CONTROL) => {
                    edit::insert(&mut p.text, &mut p.cur, " ⏎ ");
                }
                KeyCode::Enter => {
                    if let Some(p) = self.prompt.take() {
                        let sel = self.sel(d).to_owned();
                        let cx = Cx {
                            data: d,
                            root: &self.root,
                            sel: &sel,
                        };
                        let e = self
                            .views
                            .get_mut(p.view)
                            .map_or(Effect::None, |v| v.prompted(&p.tag, p.text, &cx));
                        self.apply(p.view, e, d, &mut out);
                    }
                }
                _ => {
                    edit::key(&mut p.text, &mut p.cur, k);
                }
            }
            return out;
        }
        if let Some(o) = &mut self.overlay {
            let page = self.body.height.saturating_sub(2).max(1) as usize;
            let max = o.lines.len().saturating_sub(page);
            match k.code {
                KeyCode::Esc | KeyCode::Char('q') => self.overlay = None,
                KeyCode::Down | KeyCode::Char('j') => o.scroll = (o.scroll + 1).min(max),
                KeyCode::Up | KeyCode::Char('k') => o.scroll = o.scroll.saturating_sub(1),
                KeyCode::PageDown | KeyCode::Char(' ') => o.scroll = (o.scroll + page).min(max),
                KeyCode::PageUp => o.scroll = o.scroll.saturating_sub(page),
                KeyCode::Home | KeyCode::Char('g') => o.scroll = 0,
                KeyCode::End | KeyCode::Char('G') => o.scroll = max,
                _ => {}
            }
            return out;
        }
        if k.code == KeyCode::Esc && self.notice.is_some() {
            self.notice = None;
            self.disarm();
            return out;
        }
        if k.code == KeyCode::Esc && self.views.get(self.tab).is_some_and(|v| v.idle()) {
            self.disarm();
            return vec![Out::Home];
        }
        let typing = self.views.get(self.tab).is_some_and(|v| v.typing());
        if !typing
            && let KeyCode::Char(c @ '1'..='9') = k.code
            && k.modifiers.difference(KeyModifiers::SHIFT).is_empty()
        {
            let i = (c as usize) - ('1' as usize);
            if i < self.views.len() {
                self.switch(i, d, &mut out);
            }
            return out;
        }
        let tab = self.tab;
        let sel = self.sel(d).to_owned();
        let cx = Cx {
            data: d,
            root: &self.root,
            sel: &sel,
        };
        let e = self
            .views
            .get_mut(tab)
            .map_or(Effect::None, |v| v.key(k, &cx));
        self.apply(tab, e, d, &mut out);
        out
    }

    pub fn mouse(&mut self, kind: Mouse, col: u16, row: u16, d: &Data) -> Vec<Out> {
        // Before the disarm below: the second click of a two-step button lands here too. A quick
        // second click reads as a double click; on a button it is just another press (the next
        // button can sit where the last one was, as ✅ after 📝 去批准).
        if matches!(kind, Mouse::Click | Mouse::Double)
            && let Some(k) = self.bar.hit(col, row)
        {
            return self.key(&k, d);
        }
        let mut out = Vec::new();
        if !self.body.contains(Position::new(col, row)) {
            self.disarm();
        }
        if row == 0 && kind == Mouse::Click {
            if let Some(i) = self
                .tab_hits
                .iter()
                .position(|(a, b)| col >= *a && col < *b)
            {
                self.switch(i, d, &mut out);
            } else if col >= self.home_hit.0 && col < self.home_hit.1 {
                out.push(Out::Home);
            }
            return out;
        }
        if !self.body.contains(Position::new(col, row)) {
            return out;
        }
        let tab = self.tab;
        let sel = self.sel(d).to_owned();
        let cx = Cx {
            data: d,
            root: &self.root,
            sel: &sel,
        };
        let e = self
            .views
            .get_mut(tab)
            .map_or(Effect::None, |v| v.mouse(kind, col, row, &cx));
        self.apply(tab, e, d, &mut out);
        out
    }

    /// The answer to a call that asked for one.
    pub fn reply(
        &mut self,
        view: usize,
        tag: &str,
        result: Result<Value, CaptainError>,
        d: &Data,
    ) -> Vec<Out> {
        let mut out = Vec::new();
        let sel = self.sel(d).to_owned();
        let cx = Cx {
            data: d,
            root: &self.root,
            sel: &sel,
        };
        let e = self
            .views
            .get_mut(view)
            .map_or(Effect::None, |v| v.reply(tag, result, &cx));
        self.apply(view, e, d, &mut out);
        out
    }

    fn disarm(&mut self) {
        for v in &mut self.views {
            v.disarm();
        }
    }

    fn switch(&mut self, i: usize, d: &Data, out: &mut Vec<Out>) {
        self.disarm();
        self.tab = i;
        let sel = self.sel(d).to_owned();
        let cx = Cx {
            data: d,
            root: &self.root,
            sel: &sel,
        };
        let e = self
            .views
            .get_mut(i)
            .map_or(Effect::None, |v| v.changed(&cx));
        self.apply(i, e, d, out);
    }

    /// Shows the tab titled `tab` and hands it `cmd`.
    fn open(&mut self, tab: &str, cmd: &str, d: &Data, out: &mut Vec<Out>) {
        let Some(i) = self.views.iter().position(|v| v.title() == tab) else {
            return;
        };
        self.switch(i, d, out);
        let sel = self.sel(d).to_owned();
        let cx = Cx {
            data: d,
            root: &self.root,
            sel: &sel,
        };
        let e = self
            .views
            .get_mut(i)
            .map_or(Effect::None, |v| v.command(cmd, &cx));
        self.apply(i, e, d, out);
    }

    fn apply(&mut self, view: usize, e: Effect, d: &Data, out: &mut Vec<Out>) {
        match e {
            Effect::None => {}
            Effect::Quit => out.push(Out::Quit),
            Effect::Call {
                label,
                method,
                params,
                confirmed,
                then,
            } => out.push(Out::Call {
                label: Some(label),
                method,
                params,
                confirmed,
                dry_run: false,
                reply: then.map(|t| (view, t)),
            }),
            Effect::Fetch {
                tag,
                method,
                params,
            } => out.push(Out::Call {
                label: None,
                method,
                params,
                confirmed: false,
                dry_run: false,
                reply: Some((view, tag)),
            }),
            Effect::Preview {
                tag,
                method,
                params,
            } => out.push(Out::Call {
                label: None,
                method,
                params,
                confirmed: false,
                dry_run: true,
                reply: Some((view, tag)),
            }),
            Effect::Select(id) => {
                if self.sel.as_deref() != Some(id.as_str()) {
                    self.sel = Some(id);
                    // Tabs that show the selected node refetch for it.
                    for e in self.changed(d) {
                        out.push(e);
                    }
                }
            }
            Effect::Tab(i) => {
                if i < self.views.len() {
                    self.switch(i, d, out);
                }
            }
            Effect::Prompt {
                label,
                tag,
                initial,
            } => {
                self.disarm();
                self.prompt = Some(Prompt {
                    label,
                    tag,
                    cur: initial.len(),
                    text: initial,
                    view,
                });
            }
            Effect::Notice(n) => self.notice = Some(n),
            Effect::Overlay { title, lines, diff } => {
                self.disarm();
                self.overlay = Some(Overlay {
                    title,
                    lines,
                    diff,
                    scroll: 0,
                });
            }
            Effect::OpenElsewhere { root, select } => {
                if root == self.root {
                    if let Some(s) = select {
                        self.apply(view, Effect::Select(s), d, out);
                    }
                } else {
                    out.push(Out::OpenElsewhere { root, select });
                }
            }
            Effect::FocusAgent => out.push(Out::FocusAgent),
            Effect::Open { tab, cmd } => self.open(tab, &cmd, d, out),
            Effect::Edit { tag, text } => out.push(Out::Edit {
                reply: (view, tag),
                text,
            }),
            Effect::Many(es) => {
                for e in es {
                    self.apply(view, e, d, out);
                }
            }
        }
    }

    pub fn draw(&mut self, f: &mut Frame<'_>, d: &Data) {
        let area = f.area();
        // Word wrap can take more rows than width / columns (a long path, CJK that can't split):
        // measure it the way it is drawn, or the end of the notice ("再按 enter 确认…") is cut off.
        let notice_h = self.notice.as_ref().map_or(0, |n| {
            let lines = notice_paragraph(n).line_count(area.width.max(1));
            u16::try_from(lines)
                .unwrap_or(area.height / 2)
                .min(area.height / 2)
        });
        // A long input wraps onto more rows (up to a few), so its start stays in sight (#307).
        let prompt_rows = self.prompt.as_ref().map(|p| {
            edit::rows(
                &format!("{}：", p.label),
                &p.text,
                p.cur,
                usize::from(area.width.max(2)),
            )
        });
        let prompt_h = prompt_rows.as_ref().map_or(0, |(r, _, _)| {
            u16::try_from(r.len().min(PROMPT_ROWS)).unwrap_or(1)
        });
        let buttons = self.buttons(d);
        // A page too short for the tree keeps its rows; the keys still work.
        let bar_h = u16::from(!buttons.is_empty() && area.height >= 8);
        let [top_r, body_r, notice_r, prompt_r, bar_r, keys_r] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Min(1),
            Constraint::Length(notice_h),
            Constraint::Length(prompt_h),
            Constraint::Length(bar_h),
            Constraint::Length(1),
        ])
        .areas(area);
        if bar_h == 0 {
            self.bar.clear();
        } else {
            let line = self.bar.layout(buttons, bar_r);
            f.render_widget(Paragraph::new(line), bar_r);
        }
        self.body = body_r;
        self.draw_top(f, d, top_r);
        let sel = self.sel(d).to_owned();
        let cx = Cx {
            data: d,
            root: &self.root,
            sel: &sel,
        };
        if !d.loaded {
            f.render_widget(Paragraph::new("加载中…").style(dim()), body_r);
        } else if cx.root_node().is_none() {
            f.render_widget(
                Paragraph::new(format!("找不到任务 {}（删了或归档了？）", self.root))
                    .style(dim())
                    .wrap(Wrap { trim: false }),
                body_r,
            );
        } else if let Some(v) = self.views.get_mut(self.tab) {
            v.draw(f, body_r, &cx);
        }
        if let Some(o) = &self.overlay {
            draw_overlay(f, o, body_r);
        }
        if let Some(n) = &self.notice {
            f.render_widget(notice_paragraph(n), notice_r);
        }
        if let Some(rows) = prompt_rows {
            draw_prompt(f, rows, prompt_r);
        }
        let keys = if self.prompt.is_some() {
            "⏎ 确定  Esc 取消".to_owned()
        } else if self.overlay.is_some() {
            "↑↓ 滚动  空格 翻页  q 关".to_owned()
        } else {
            let mut hints = self
                .views
                .get(self.tab)
                .map(|v| v.hints(&cx))
                .unwrap_or_default();
            if self.views.len() > 1 {
                hints.push(format!("1–{} 切换", self.views.len()));
            }
            hints.join("  ")
        };
        f.render_widget(
            Paragraph::new(fit(&keys, keys_r.width as usize)).style(dim()),
            keys_r,
        );
    }

    /// The bar's buttons now: the prompt's or overlay's while one is open, else the tab's.
    fn buttons(&self, d: &Data) -> Vec<Button> {
        if self.prompt.is_some() {
            return vec![
                Button::new("✅", "确定", "⏎", KeyCode::Enter),
                Button::new("❌", "取消", "Esc", KeyCode::Esc),
            ];
        }
        if self.overlay.is_some() {
            return vec![
                Button::new("🔼", "上翻", "PgUp", KeyCode::PageUp),
                Button::new("🔽", "下翻", "空格", KeyCode::PageDown),
                Button::ch("❌", "关", "q", 'q'),
            ];
        }
        if !d.loaded {
            return Vec::new();
        }
        let sel = self.sel(d).to_owned();
        let cx = Cx {
            data: d,
            root: &self.root,
            sel: &sel,
        };
        if cx.root_node().is_none() {
            return Vec::new();
        }
        self.views
            .get(self.tab)
            .map(|v| v.buttons(&cx))
            .unwrap_or_default()
    }

    fn draw_top(&mut self, f: &mut Frame<'_>, d: &Data, r: Rect) {
        let mut spans: Vec<Span<'static>> = Vec::new();
        let mut tabs = Vec::new();
        for (i, v) in self.views.iter().enumerate() {
            let label = format!(" {}{} {} ", tab_emoji(v.title()), i + 1, v.title());
            let style = if i == self.tab {
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD | Modifier::REVERSED)
            } else {
                dim()
            };
            tabs.push(Span::styled(label, style));
        }
        // Tabs go first: a long title is cut, never the tabs.
        self.tab_hits.clear();
        let mut col = 0usize;
        for s in &tabs {
            let w = s.content.width();
            self.tab_hits.push((
                r.x + u16::try_from(col).unwrap_or(u16::MAX),
                r.x + u16::try_from(col + w).unwrap_or(u16::MAX),
            ));
            col += w;
        }
        spans.extend(tabs);
        // Home is one click away, wherever the page is.
        let home = " 🏠主页 ";
        let at = r.x + u16::try_from(col).unwrap_or(u16::MAX);
        self.home_hit = (at, at + u16::try_from(home.width()).unwrap_or(0));
        col += home.width();
        spans.push(Span::styled(home, Style::default().fg(Color::Cyan)));
        if let Some(root) = d.node(&self.root) {
            let right = progress_text(root);
            let offline = if d.loaded && !d.connected { 18 } else { 0 };
            let room = (r.width as usize).saturating_sub(col + 1 + right.width() + offline);
            let title = fit(&format!("{} {}", icon_of(d, root), root.title), room);
            spans.push(Span::raw(" "));
            spans.push(Span::styled(
                title,
                Style::default().add_modifier(Modifier::BOLD),
            ));
            spans.push(Span::styled(right, dim()));
        }
        if d.loaded && !d.connected {
            // Without this, data from before the daemon went away reads as live (#264).
            spans.push(Span::styled(
                " · 未连接 captaind",
                Style::default().fg(Color::Red),
            ));
        }
        f.render_widget(Paragraph::new(Line::from(spans)), r);
    }
}

/// The prompt's rows, the label bold, the cursor where the typing goes.
fn draw_prompt(
    f: &mut Frame<'_>,
    (rows, lead, (crow, ccol)): (Vec<String>, Vec<usize>, (usize, usize)),
    prompt_r: Rect,
) {
    // The rows around the cursor, when there are more than fit.
    let first = (crow + 1).saturating_sub(PROMPT_ROWS);
    let bold = Style::default().add_modifier(Modifier::BOLD);
    let lines: Vec<Line<'_>> = rows
        .iter()
        .zip(&lead)
        .skip(first)
        .take(PROMPT_ROWS)
        .map(|(r, l)| {
            let cut = r
                .char_indices()
                .scan(0usize, |w, (i, c)| {
                    let at = *w;
                    *w += unicode_width::UnicodeWidthChar::width(c).unwrap_or(0);
                    Some((i, at))
                })
                .find(|(_, at)| at >= l)
                .map_or(r.len(), |(i, _)| i);
            let (head, tail) = r.split_at(cut);
            Line::from(vec![
                Span::styled(head.to_owned(), bold),
                Span::raw(tail.to_owned()),
            ])
        })
        .collect();
    f.render_widget(Paragraph::new(lines), prompt_r);
    let y = prompt_r.y + u16::try_from(crow - first).unwrap_or(0);
    let x = prompt_r.x + u16::try_from(ccol).unwrap_or(0);
    f.set_cursor_position(Position::new(
        x.min(prompt_r.right().saturating_sub(1)),
        y.min(prompt_r.bottom().saturating_sub(1)),
    ));
}

/// Tabs read as buttons: an emoji before the number (the number stays next to the name, which
/// `1 任务` searches rely on).
fn tab_emoji(title: &str) -> &'static str {
    match title {
        "任务" => "🌳",
        "plan" => "📝",
        "代码" => "💻",
        "报告" => "📊",
        "试验" => "🧪",
        _ => "",
    }
}
