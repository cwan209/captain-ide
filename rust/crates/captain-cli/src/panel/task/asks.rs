//! Needs you on the task page: the card for what the selected node waits on, and the keys that
//! answer it (TS TUI views.ts drawDetail / app.ts taskKey). `]` steps to the next ask anywhere
//! (another ask on the same node first, #175), `}` / `{` to the next tree with something open
//! (review tree by tree, #103). A permission only the terminal can answer takes the agent's
//! terminal over instead of deciding here.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph};
use serde_json::json;

use super::{Cx, Effect, askview};
use crate::panel::edit;
use crate::panel::model::{Ask, Data, Node};
use crate::panel::wrap::{wrap_line, wrap_lines};
use unicode_segmentation::UnicodeSegmentation;

/// The daemon ends a permission it can no longer decide in Captain with this line
/// (protocol `ANSWER_IN_TERMINAL`).
pub const ANSWER_IN_TERMINAL: &str = "Answer it in the run's terminal.";

#[must_use]
pub fn decidable_in_captain(a: &Ask) -> bool {
    a.kind == "permission" && !a.body.ends_with(ANSWER_IN_TERMINAL)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputKind {
    /// Deny a permission, with the reason typed.
    Deny,
    Answer,
    /// `i`: a message about the node, to its live agent or else to Captain.
    Message,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Input {
    pub kind: InputKind,
    /// The ask answered, or the node messaged.
    pub target: String,
    pub text: String,
    /// Cursor, a byte offset into `text`.
    pub cur: usize,
}

impl Input {
    fn new(kind: InputKind, target: String) -> Self {
        Self {
            kind,
            target,
            text: String::new(),
            cur: 0,
        }
    }
}

#[derive(Debug, Default)]
pub struct NeedsYou {
    /// The ask `]` stepped to; the card shows it while its node is selected.
    pub stepped: Option<String>,
    /// The ask whose card is unfolded (`e`).
    pub expanded: Option<String>,
    /// Rows scrolled down in a card taller than its room (`PgDn`/`PgUp`), with the ask it is for,
    /// so a long permission command can be read to the end before allowing it.
    pub scroll: Option<(String, usize)>,
    /// The last scroll row the drawn card allowed, so `PgUp` after overshooting moves at once.
    scroll_max: std::cell::Cell<usize>,
    pub input: Option<Input>,
    /// `t` pressed once on this node: a second `t` starts the verifier (a run that costs money,
    /// so stray typing on the page only asks).
    pub verify_armed: Option<String>,
    /// `y` pressed once on this permission (its ask id): a second `y` allows it, so text typed
    /// into the wrong pane cannot approve an agent's permission (Luke 12/19, like plan approval).
    pub allow_armed: Option<String>,
}

/// Where an ask sits in the review: `2/3` of its tree, and which tree of how many.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReviewPos {
    pub in_tree: usize,
    pub of_tree: usize,
    pub tree: usize,
    pub trees: usize,
}

#[must_use]
pub fn review_pos(d: &Data, ask_id: &str) -> Option<ReviewPos> {
    let t = d
        .ask_trees
        .iter()
        .position(|t| t.asks.iter().any(|a| a.id == ask_id))?;
    let tree = &d.ask_trees[t];
    Some(ReviewPos {
        in_tree: tree.asks.iter().position(|a| a.id == ask_id)? + 1,
        of_tree: tree.asks.len(),
        tree: t + 1,
        trees: d.ask_trees.len(),
    })
}

/// The nearest live leader on or above a node: where `r` sends a permission ask (#194).
#[must_use]
pub fn leader_for(d: &Data, n: &Node) -> Option<String> {
    let mut cur = Some(n);
    while let Some(node) = cur {
        if let Some(run) = node.leader_run_id.as_ref().and_then(|r| d.runs.get(r))
            && run.ended_at.is_none()
        {
            return Some(run.id.clone());
        }
        cur = node.parent_id.as_deref().and_then(|p| d.node(p));
    }
    None
}

/// `PASS`, `PARTIAL 10/12`, `FAIL`; a failed verify command reads `FAIL 检查`.
#[must_use]
pub fn verdict_text(n: &Node) -> Option<String> {
    let v = n.verdict.as_ref()?;
    let score = match (v.passed, v.total) {
        (Some(p), Some(t)) => format!(" {p}/{t}"),
        _ => String::new(),
    };
    let stage = if v.stage == "commands" && v.result != "pass" {
        " 检查"
    } else {
        ""
    };
    Some(format!("{}{score}{stage}", v.result.to_uppercase()))
}

/// A permission only the terminal can answer ends with why and where; collapsed, the card cut
/// exactly that off behind "…" (Mac mini 12/17), so it goes first.
#[must_use]
pub fn terminal_first(body: &str) -> Vec<String> {
    match body.rfind("\n\n") {
        Some(cut) => vec![body[cut + 2..].to_owned(), body[..cut].to_owned()],
        None => vec![body.to_owned()],
    }
}

/// The key hints under a card.
#[must_use]
pub fn hints(d: &Data, n: &Node, a: &Ask) -> String {
    match a.kind.as_str() {
        "permission" if !decidable_in_captain(a) => "y 接管终端，在对话框里答".into(),
        "permission" => {
            let route = if leader_for(d, n).is_some() {
                "  r 转给 leader"
            } else {
                ""
            };
            format!("y y 允许  n 拒绝并说明{route}")
        }
        "verify_fail" => "t 重验  a 回答  x 不处理".into(),
        // A note, not a question: the run was resumed already (S 12/19, a bare answer box left
        // the person guessing what to type).
        "interrupted" => "x 知道了  a 给它留话".into(),
        _ if askview::is_void(a) => "t 重验  a 回答  x 不处理".into(),
        _ => "a 回答  x 不处理".into(),
    }
}

fn first_of_root(d: &Data, root: &str) -> Option<usize> {
    let asks: Vec<&Ask> = d.asks().collect();
    asks.iter()
        .position(|a| a.task_id.as_deref().is_some_and(|t| d.root_of(t) == root))
}

impl NeedsYou {
    pub fn disarm(&mut self) {
        self.verify_armed = None;
    }

    /// The ask a node's card shows: the one `]` stepped to when it is this node's (a node can hold
    /// several, #175), else its first. A plan review has its own card, the plan tab's (T2).
    #[must_use]
    pub fn card_ask<'a>(&self, d: &'a Data, n: &Node) -> Option<&'a Ask> {
        let mine =
            |a: &&Ask| a.task_id.as_deref() == Some(n.id.as_str()) && a.kind != "plan_review";
        if let Some(a) = self
            .stepped
            .as_deref()
            .and_then(|id| d.asks().find(|a| a.id == id))
            .filter(mine)
        {
            return Some(a);
        }
        d.asks().find(mine)
    }

    /// Go to `a`: select its node here, or show its tree's window.
    fn go(&mut self, d: &Data, here_root: &str, a: &Ask) -> Effect {
        self.stepped = Some(a.id.clone());
        self.input = None;
        let Some(task) = a.task_id.clone() else {
            return Effect::info("这件事不属于哪个任务：在 Captain 那里答");
        };
        let root = d.root_of(&task).to_owned();
        if root == here_root {
            Effect::Select(task)
        } else {
            Effect::OpenElsewhere {
                root,
                select: Some(task),
            }
        }
    }

    /// `]`: the next open ask after the one on screen, wrapping.
    pub fn next(&mut self, d: &Data, sel: Option<&Node>, here_root: &str) -> Effect {
        let asks: Vec<&Ask> = d.asks().collect();
        if asks.is_empty() {
            return Effect::info("没有等你的事");
        }
        let cur = sel.and_then(|n| {
            let on_card = self.card_ask(d, n).map(|a| a.id.clone());
            asks.iter().position(|a| Some(&a.id) == on_card.as_ref())
        });
        let next = cur.map_or(0, |i| (i + 1) % asks.len());
        let a = asks[next].clone();
        self.go(d, here_root, &a)
    }

    /// `}` / `{`: the first ask of the next or previous tree with something open, wrapping.
    pub fn step_tree(&mut self, d: &Data, here_root: &str, forward: bool) -> Effect {
        let trees = &d.ask_trees;
        if trees.is_empty() {
            return Effect::info("没有哪棵树在等你");
        }
        let n = trees.len();
        let i = trees.iter().position(|t| t.root_id == here_root);
        let next = match (i, forward) {
            (Some(i), true) => (i + 1) % n,
            (Some(i), false) => (i + n - 1) % n,
            (None, true) => 0,
            (None, false) => n - 1,
        };
        let Some(first) = trees[next].asks.first().cloned() else {
            return Effect::None;
        };
        // Stay on this tree's first ask when it is the only one with asks.
        let _ = first_of_root(d, here_root);
        self.go(d, here_root, &first)
    }

    /// Keys on the task page's tree with `sel` selected. `None` = not a Needs-you key.
    pub fn key(&mut self, d: &Data, sel: &Node, here_root: &str, k: &KeyEvent) -> Option<Effect> {
        if self.input.is_some() {
            return Some(self.input_key(d, k));
        }
        if k.modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
        {
            return None;
        }
        if let (KeyCode::PageDown | KeyCode::PageUp, Some(a)) = (k.code, self.card_ask(d, sel)) {
            let at = self.scrolled(&a.id);
            let at = if k.code == KeyCode::PageDown {
                (at + 5).min(self.scroll_max.get())
            } else {
                at.saturating_sub(5)
            };
            self.scroll = Some((a.id.clone(), at));
            return Some(Effect::None);
        }
        let KeyCode::Char(c) = k.code else {
            self.verify_armed = None;
            self.allow_armed = None;
            return (k.code == KeyCode::Enter).then_some(Effect::FocusAgent);
        };
        let armed = self.verify_armed.take();
        let allow_armed = self.allow_armed.take();
        let ask = self.card_ask(d, sel).cloned();
        let title = sel.title.clone();
        Some(match (c, ask) {
            (']', _) => self.next(d, Some(sel), here_root),
            ('}', _) => self.step_tree(d, here_root, true),
            ('{', _) => self.step_tree(d, here_root, false),
            ('i', _) => {
                self.input = Some(Input::new(InputKind::Message, sel.id.clone()));
                Effect::None
            }
            ('t', _) => {
                if sel.phase == "draft" {
                    Effect::error(vec!["草稿还没批准：按 2 到 plan 页，y 按两次批准".into()])
                } else if armed.as_deref() != Some(sel.id.as_str()) {
                    self.verify_armed = Some(sel.id.clone());
                    Effect::info(format!(
                        "再按一次 t 让 verifier 重验「{title}」（会起一个 run）"
                    ))
                } else {
                    Effect::call(
                        format!("重验「{title}」"),
                        "task.verify",
                        json!({"id": sel.id}),
                    )
                }
            }
            ('y' | 'n', Some(a)) if a.kind == "permission" && !decidable_in_captain(&a) => {
                match a.run_id {
                    Some(run) => take_over(&run),
                    None => Effect::error(vec!["这个 ask 没有可接管的终端".into()]),
                }
            }
            ('y', Some(a)) if a.kind == "permission" => {
                if allow_armed.as_deref() == Some(a.id.as_str()) {
                    Effect::call(
                        "允许",
                        "ask.decide",
                        json!({"id": a.id, "decision": "allow"}),
                    )
                } else {
                    self.allow_armed = Some(a.id);
                    Effect::info("再按一次 y 允许（按别的键取消）")
                }
            }
            ('n', Some(a)) if a.kind == "permission" => {
                self.input = Some(Input::new(InputKind::Deny, a.id));
                Effect::None
            }
            ('r', Some(a)) => match leader_for(d, sel) {
                Some(leader) => Effect::call(
                    "转给 leader",
                    "ask.route",
                    json!({"id": a.id, "routeTo": format!("leader:{leader}")}),
                ),
                // No leader above: the card offers no r, so the key does nothing (#194).
                None => Effect::None,
            },
            ('a', Some(a)) if a.kind != "permission" && a.kind != "plan_review" => {
                self.input = Some(Input::new(InputKind::Answer, a.id));
                Effect::None
            }
            ('x', Some(a)) if a.kind != "permission" => dismiss(&a),
            ('e', Some(a)) => {
                self.expanded = if self.expanded.as_deref() == Some(a.id.as_str()) {
                    None
                } else {
                    Some(a.id)
                };
                Effect::None
            }
            _ => return None,
        })
    }

    fn input_key(&mut self, d: &Data, k: &KeyEvent) -> Effect {
        let Some(input) = &mut self.input else {
            return Effect::None;
        };
        match k.code {
            KeyCode::Esc => self.input = None,
            // Alt/Shift+Enter or Ctrl+J add a line; Enter sends.
            KeyCode::Enter
                if k.modifiers
                    .intersects(KeyModifiers::ALT | KeyModifiers::SHIFT) =>
            {
                edit::insert(&mut input.text, &mut input.cur, "\n");
            }
            KeyCode::Char('j') if k.modifiers.contains(KeyModifiers::CONTROL) => {
                edit::insert(&mut input.text, &mut input.cur, "\n");
            }
            KeyCode::Enter => return self.submit(d),
            _ => {
                edit::key(&mut input.text, &mut input.cur, k);
            }
        }
        Effect::None
    }

    fn submit(&mut self, d: &Data) -> Effect {
        let Some(input) = self.input.take() else {
            return Effect::None;
        };
        let text = input.text.trim().to_owned();
        match input.kind {
            InputKind::Deny => {
                let mut params = json!({"id": input.target, "decision": "deny"});
                if !text.is_empty() {
                    params["message"] = json!(text);
                }
                Effect::call("拒绝", "ask.decide", params)
            }
            InputKind::Answer | InputKind::Message if text.is_empty() => Effect::None,
            InputKind::Answer => Effect::call(
                "回答",
                "ask.answer",
                json!({"id": input.target, "text": text}),
            ),
            InputKind::Message => {
                let Some(node) = d.node(&input.target) else {
                    return Effect::None;
                };
                // A node with a live agent gets the message straight from you, so the agent reads
                // it as your own words (#132): relayed by Captain it reads as another session's,
                // and the agent rightly refuses what only you can allow.
                if let Some(run) = node
                    .current_run_id
                    .as_ref()
                    .and_then(|r| d.runs.get(r))
                    .filter(|r| r.ended_at.is_none())
                {
                    return Effect::call(
                        "直接发给 agent（以你的身份）",
                        "run.send",
                        json!({"id": run.id, "text": text}),
                    );
                }
                // No agent yet: Captain routes it, with the task's id to find the work. In v2
                // Captain is a real terminal, where captain.send is refused ("open in a
                // terminal"): the message is typed into its terminal as the person's own.
                let short = &node.id[node.id.len().saturating_sub(8)..];
                let msg = format!("[关于任务「{}」({short})] {text}", node.title);
                match d
                    .runs
                    .values()
                    .find(|r| r.role == "captain" && r.ended_at.is_none())
                {
                    Some(captain) => Effect::call(
                        "发给 captain",
                        "run.send",
                        json!({"id": captain.id, "text": msg}),
                    ),
                    None => Effect::call("发给 captain", "captain.send", json!({"text": msg})),
                }
            }
        }
    }

    /// Keys on the task tab, before the tree's own: `None` = not a Needs-you key.
    pub fn key_cx(&mut self, k: &KeyEvent, cx: &Cx<'_>) -> Option<Effect> {
        let sel = cx.sel_node()?;
        self.key(cx.data, sel, cx.root, k)
    }

    /// While a reply or message is being typed, every key is the line's.
    #[must_use]
    pub fn typing(&self) -> bool {
        self.input.is_some()
    }

    /// Draws the card for the selected node at the top of `area`; returns the rows it took.
    pub fn draw_cx(&self, f: &mut Frame<'_>, area: Rect, cx: &Cx<'_>) -> u16 {
        let Some(sel) = cx.sel_node() else {
            return 0;
        };
        let h = self.height(cx.data, sel, area.width, area.height);
        if h < 3 {
            return 0;
        }
        self.draw(f, cx.data, sel, Rect { height: h, ..area });
        h
    }

    /// Rows the card wants at `width`, so the frame can leave room for it under the node detail.
    #[must_use]
    pub fn height(&self, d: &Data, n: &Node, width: u16, room: u16) -> u16 {
        let Some(a) = self.card_ask(d, n) else {
            return self.message_height();
        };
        let inner = usize::from(width.saturating_sub(2)).max(1);
        let lines: usize = body_of(d, a)
            .iter()
            .flat_map(|b| b.split('\n'))
            .map(|l| wrap_line(&Line::raw(l), inner, 0, "").len())
            .sum();
        let want = u16::try_from(lines + 3).unwrap_or(u16::MAX);
        let expanded = self.expanded.as_deref() == Some(a.id.as_str());
        // Collapsed, it still takes what the panel can spare beyond a few lines for the node's
        // brief: a plan note or a short command then reads whole without `e` (#184).
        let h = if expanded {
            want
        } else {
            want.min(room.saturating_sub(8).max(9))
        };
        h.min(room)
    }

    fn scrolled(&self, ask: &str) -> usize {
        self.scroll
            .as_ref()
            .filter(|(id, _)| id == ask)
            .map_or(0, |(_, n)| *n)
    }

    fn message_height(&self) -> u16 {
        if self
            .input
            .as_ref()
            .is_some_and(|i| i.kind == InputKind::Message)
        {
            3
        } else {
            0
        }
    }

    /// The card (or the `i` message line) for `n`, in `area`.
    pub fn draw(&self, f: &mut Frame<'_>, data: &Data, node: &Node, area: Rect) {
        if area.height < 3 {
            return;
        }
        f.render_widget(Clear, area);
        let Some(a) = self.card_ask(data, node) else {
            if let Some(input) = self.input.as_ref().filter(|i| i.kind == InputKind::Message) {
                let block = Block::default()
                    .borders(Borders::ALL)
                    .border_style(accent())
                    .title(format!(" 发消息 · 关于「{}」 ", node.title));
                let inner = block.inner(area);
                f.render_widget(block, area);
                f.render_widget(Paragraph::new(input_line(input)), inner);
            }
            return;
        };
        let pos = review_pos(data, &a.id).map_or_else(
            || {
                let all: Vec<&Ask> = data.asks().collect();
                let i = all.iter().position(|x| x.id == a.id).map_or(0, |i| i + 1);
                format!("{i}/{}", all.len())
            },
            |p| {
                let trees = if p.trees > 1 {
                    format!(" · 树 {}/{}", p.tree, p.trees)
                } else {
                    String::new()
                };
                format!("这棵树 {}/{}{trees}", p.in_tree, p.of_tree)
            },
        );
        let body: Vec<String> = body_of(data, a)
            .iter()
            .flat_map(|b| b.split('\n').map(str::to_owned).collect::<Vec<_>>())
            .collect();
        let inner_h = usize::from(area.height.saturating_sub(3)).max(1);
        let width = usize::from(area.width.saturating_sub(2)).max(1);
        let lines: Vec<Line<'_>> = body
            .iter()
            .map(|l| Line::styled(l.clone(), line_style(a, l)))
            .collect();
        let lines = wrap_lines(&lines, width);
        let wrapped = lines.len();
        let expanded = self.expanded.as_deref() == Some(a.id.as_str());
        self.scroll_max.set(wrapped.saturating_sub(inner_h));
        let top = self.scrolled(&a.id).min(self.scroll_max.get());
        let fold = if wrapped > inner_h && !expanded {
            format!(" · e 展开 · PgDn 下翻 {}/{wrapped}", top + inner_h)
        } else if wrapped > inner_h {
            format!(" · PgDn 下翻 {}/{wrapped} · e 收起", top + inner_h)
        } else if expanded {
            " · e 收起".into()
        } else {
            String::new()
        };
        let block = Block::default()
            .borders(Borders::ALL)
            .border_style(accent())
            .title(Span::styled(
                format!(" 等你 · {pos}{fold} "),
                accent().add_modifier(Modifier::BOLD),
            ));
        let inner = block.inner(area);
        f.render_widget(block, area);
        let body_r = Rect {
            height: inner.height.saturating_sub(1),
            ..inner
        };
        f.render_widget(
            Paragraph::new(lines).scroll((u16::try_from(top).unwrap_or(u16::MAX), 0)),
            body_r,
        );
        let last = Rect {
            y: inner.y + inner.height.saturating_sub(1),
            height: 1,
            ..inner
        };
        let foot = match self.input.as_ref().filter(|i| i.target == a.id) {
            Some(input) => input_line(input),
            None => Line::styled(hints(data, node, a), keys()),
        };
        f.render_widget(Paragraph::new(foot), last);
    }
}

/// `x`: an interrupted run's note is acknowledged, anything else is set aside.
fn dismiss(a: &Ask) -> Effect {
    let label = if a.kind == "interrupted" {
        "知道了"
    } else {
        "不处理"
    };
    Effect::call(label, "ask.dismiss", json!({"id": a.id}))
}

/// Take the run over, then move the keyboard to the agent pane, where its dialog waits.
///
/// The focus waits for the daemon's answer ([`TAKEN_OVER`]): sent at once, the agent pane's own
/// take and its hand-back on leaving could reach the daemon before this call, which then left the
/// run taken over with nobody in its terminal (flaky under load, T1 12/19).
fn take_over(run: &str) -> Effect {
    Effect::Call {
        label: "接管终端（在对话框里选 Yes 或 No）".into(),
        method: "run.takeover",
        params: json!({"id": run, "on": true}),
        confirmed: false,
        then: Some(TAKEN_OVER.into()),
    }
}

/// The reply tag of [`take_over`]: on success the page moves the keyboard to the agent pane.
pub const TAKEN_OVER: &str = "taken-over";

fn body_of(d: &Data, a: &Ask) -> Vec<String> {
    if a.kind == "permission" && !decidable_in_captain(a) {
        return terminal_first(&a.body);
    }
    // A failed check leads with the node's verdict, as the tree shows it.
    let verdict = (a.kind == "verify_fail")
        .then(|| a.task_id.as_deref().and_then(|t| d.node(t)))
        .flatten()
        .and_then(verdict_text);
    let body = askview::person_text(a).unwrap_or_else(|| a.body.clone());
    match verdict {
        Some(v) => vec![format!("verdict {v}"), body],
        None => vec![body],
    }
}

/// The typed text, or while empty the hint as a placeholder in the input line: on the line above
/// it covered the question being answered (#177).
fn input_line(input: &Input) -> Line<'static> {
    // The cursor is drawn as a reversed cell: this line has no terminal cursor of its own.
    let cur = input.cur.min(input.text.len());
    let (before, after) = input.text.split_at(cur);
    let mut rest = after.graphemes(true);
    let at = rest.next().unwrap_or(" ").replace('\n', "⏎");
    let mut spans = vec![
        Span::raw(format!("> {}", before.replace('\n', " ⏎ "))),
        Span::styled(at, Style::default().add_modifier(Modifier::REVERSED)),
        Span::raw(rest.collect::<String>().replace('\n', " ⏎ ")),
    ];
    if input.text.is_empty() {
        let hint = match input.kind {
            InputKind::Deny => "拒绝的理由（可空）· enter 发送 · esc 取消",
            _ => "enter 发送 · esc 取消",
        };
        spans.push(Span::styled(hint, Style::default().fg(Color::DarkGray)));
    }
    Line::from(spans)
}

fn line_style(a: &Ask, l: &str) -> Style {
    if a.kind == "permission" && l.ends_with(ANSWER_IN_TERMINAL) {
        Style::default().fg(Color::Yellow)
    } else {
        Style::default()
    }
}

/// The card waits on the person: red, the one colour kept for that (Luke 12/20).
fn accent() -> Style {
    Style::default().fg(Color::Red)
}

fn keys() -> Style {
    Style::default().fg(Color::Red).add_modifier(Modifier::BOLD)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::panel::model::{AskTree, Run};
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use unicode_width::UnicodeWidthStr;

    fn node(id: &str, parent: Option<&str>, title: &str) -> Node {
        Node {
            id: id.into(),
            title: title.into(),
            parent_id: parent.map(Into::into),
            display_state: "running".into(),
            phase: "active".into(),
            ..Node::default()
        }
    }

    fn ask(id: &str, task: &str, kind: &str, body: &str) -> Ask {
        Ask {
            id: id.into(),
            task_id: Some(task.into()),
            run_id: Some("r_1".into()),
            kind: kind.into(),
            body: body.into(),
            state: "open".into(),
            ..Ask::default()
        }
    }

    /// Two trees: 修登录 (`t_1`) with children `t_2`, `t_3`; Wiki (`t_4`).
    fn data(asks: Vec<(&str, Vec<Ask>)>) -> Data {
        let mut d = Data {
            nodes: vec![
                node("t_1", None, "修登录"),
                node("t_2", Some("t_1"), "复现 bug"),
                node("t_3", Some("t_1"), "改重试"),
                node("t_4", None, "Wiki"),
            ],
            loaded: true,
            connected: true,
            ..Data::default()
        };
        d.ask_trees = asks
            .into_iter()
            .map(|(root, asks)| AskTree {
                root_id: root.into(),
                title: root.into(),
                asks,
            })
            .collect();
        d
    }

    fn key(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)
    }

    fn code(c: KeyCode) -> KeyEvent {
        KeyEvent::new(c, KeyModifiers::NONE)
    }

    fn screen(ny: &NeedsYou, data: &Data, node: &Node, w: u16, h: u16) -> String {
        let (d, n) = (data, node);
        let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
        term.draw(|f| ny.draw(f, d, n, f.area())).unwrap();
        let buf = term.backend().buffer().clone();
        (0..h)
            .map(|y| {
                let mut line = String::new();
                let mut col = 0;
                while col < w {
                    let sym = buf[(col, y)].symbol();
                    line.push_str(sym);
                    col += u16::try_from(sym.width().max(1)).unwrap();
                }
                line.trim_end().to_owned()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn bracket_steps_through_a_node_then_the_tree_then_the_next_tree() {
        let d = data(vec![
            (
                "t_1",
                vec![
                    ask("a_1", "t_2", "question", "第一个问题"),
                    ask("a_2", "t_2", "question", "第二个问题"),
                    ask("a_3", "t_3", "verify_fail", "lint broke"),
                ],
            ),
            ("t_4", vec![ask("a_4", "t_4", "question", "wiki?")]),
        ]);
        let mut ny = NeedsYou::default();
        let t2 = d.node("t_2").unwrap().clone();
        // From nothing: the first ask, on this page.
        assert_eq!(ny.next(&d, None, "t_1"), Effect::Select("t_2".into()));
        assert_eq!(ny.card_ask(&d, &t2).unwrap().id, "a_1");
        // A second ask on the same node is reached (#175).
        assert_eq!(
            ny.key(&d, &t2, "t_1", &key(']')),
            Some(Effect::Select("t_2".into()))
        );
        assert_eq!(ny.card_ask(&d, &t2).unwrap().id, "a_2");
        assert_eq!(
            ny.key(&d, &t2, "t_1", &key(']')),
            Some(Effect::Select("t_3".into()))
        );
        let t3 = d.node("t_3").unwrap().clone();
        // The next is in another tree: its window opens on the node.
        assert_eq!(
            ny.key(&d, &t3, "t_1", &key(']')),
            Some(Effect::OpenElsewhere {
                root: "t_4".into(),
                select: Some("t_4".into())
            })
        );
        // } / { walk trees.
        assert_eq!(
            ny.key(&d, &t3, "t_1", &key('}')),
            Some(Effect::OpenElsewhere {
                root: "t_4".into(),
                select: Some("t_4".into())
            })
        );
        assert_eq!(
            ny.step_tree(&d, "t_4", true),
            Effect::OpenElsewhere {
                root: "t_1".into(),
                select: Some("t_2".into())
            }
        );
        let pos = review_pos(&d, "a_2").unwrap();
        assert_eq!(
            (pos.in_tree, pos.of_tree, pos.tree, pos.trees),
            (2, 3, 1, 2)
        );
    }

    #[test]
    fn permission_allow_or_deny_with_a_reason() {
        let d = data(vec![(
            "t_1",
            vec![ask("a_1", "t_2", "permission", "Bash: touch approved.txt")],
        )]);
        let t2 = d.node("t_2").unwrap().clone();
        let mut ny = NeedsYou::default();
        let out = screen(&ny, &d, &t2, 50, 6);
        assert!(out.contains("等你 · 这棵树 1/1"), "{out}");
        assert!(out.contains("touch approved.txt"), "{out}");
        assert!(out.contains("y 允许  n 拒绝并说明"), "{out}");
        assert!(!out.contains("r 转给"), "no leader, no r: {out}");
        // One y only asks; another key in between cancels it.
        assert_eq!(
            ny.key(&d, &t2, "t_1", &key('y')),
            Some(Effect::info("再按一次 y 允许（按别的键取消）"))
        );
        ny.key(&d, &t2, "t_1", &key('e'));
        assert!(matches!(
            ny.key(&d, &t2, "t_1", &key('y')),
            Some(Effect::Notice { .. })
        ));
        let Some(Effect::Call { method, params, .. }) = ny.key(&d, &t2, "t_1", &key('y')) else {
            panic!("allow")
        };
        assert_eq!(
            (method, &params["decision"]),
            ("ask.decide", &json!("allow"))
        );
        assert_eq!(ny.key(&d, &t2, "t_1", &key('n')), Some(Effect::None));
        // While typing, y is a letter, not allow.
        for c in "不许 y".chars() {
            assert_eq!(ny.key(&d, &t2, "t_1", &key(c)), Some(Effect::None));
        }
        ny.key(&d, &t2, "t_1", &code(KeyCode::Backspace));
        ny.key(&d, &t2, "t_1", &code(KeyCode::Backspace));
        let Some(Effect::Call { params, .. }) = ny.key(&d, &t2, "t_1", &code(KeyCode::Enter))
        else {
            panic!("deny")
        };
        assert_eq!(
            params,
            json!({"id": "a_1", "decision": "deny", "message": "不许"})
        );
        assert!(ny.input.is_none());
    }

    #[test]
    fn a_long_permission_scrolls_to_its_last_line() {
        let body: Vec<String> = (1..=20).map(|i| format!("line {i}")).collect();
        let d = data(vec![(
            "t_1",
            vec![ask("a_1", "t_2", "permission", &body.join("\n"))],
        )]);
        let t2 = d.node("t_2").unwrap().clone();
        let mut ny = NeedsYou::default();
        let out = screen(&ny, &d, &t2, 50, 8);
        assert!(out.contains("PgDn 下翻 5/"), "{out}");
        assert!(!out.contains("line 20"), "{out}");
        for _ in 0..9 {
            assert_eq!(
                ny.key(&d, &t2, "t_1", &code(KeyCode::PageDown)),
                Some(Effect::None)
            );
        }
        let out = screen(&ny, &d, &t2, 50, 8);
        assert!(out.contains("line 20"), "stops at the end: {out}");
        assert!(out.contains("y 允许"), "keys stay: {out}");
        ny.key(&d, &t2, "t_1", &code(KeyCode::PageUp));
        let out = screen(&ny, &d, &t2, 50, 8);
        assert!(!out.contains("line 20"), "{out}");
    }

    #[test]
    fn a_permission_only_the_terminal_can_answer_takes_it_over() {
        let body =
            format!("Bash: touch approved.txt\n\nCaptain waited too long. {ANSWER_IN_TERMINAL}");
        let d = data(vec![("t_1", vec![ask("a_1", "t_2", "permission", &body)])]);
        let t2 = d.node("t_2").unwrap().clone();
        let mut ny = NeedsYou::default();
        let out = screen(&ny, &d, &t2, 80, 7);
        assert!(out.contains("y 接管终端"), "{out}");
        assert!(!out.contains("y 允许"), "{out}");
        // Why and where lead the card.
        let why = out.find("Answer it in").unwrap();
        assert!(why < out.find("touch approved").unwrap(), "{out}");
        assert_eq!(ny.key(&d, &t2, "t_1", &key('y')), Some(take_over("r_1")));
    }

    #[test]
    fn an_interrupted_run_is_a_note_to_acknowledge() {
        let d = data(vec![(
            "t_1",
            vec![ask(
                "a_1",
                "t_2",
                "interrupted",
                "resumed, step may not have finished",
            )],
        )]);
        let t2 = d.node("t_2").unwrap().clone();
        let mut ny = NeedsYou::default();
        assert!(screen(&ny, &d, &t2, 50, 6).contains("x 知道了  a 给它留话"));
        let Some(Effect::Call { method, label, .. }) = ny.key(&d, &t2, "t_1", &key('x')) else {
            panic!("dismiss")
        };
        assert_eq!((method, label.as_str()), ("ask.dismiss", "知道了"));
    }

    #[test]
    fn verify_fail_re_verifies_answers_and_dismisses() {
        let d = data(vec![(
            "t_1",
            vec![ask("a_1", "t_2", "verify_fail", "lint broke")],
        )]);
        let mut t2 = d.node("t_2").unwrap().clone();
        let mut ny = NeedsYou::default();
        assert!(screen(&ny, &d, &t2, 50, 6).contains("t 重验  a 回答  x 不处理"));
        // The first t only asks: a verifier is a run.
        assert!(matches!(
            ny.key(&d, &t2, "t_1", &key('t')),
            Some(Effect::Notice(n)) if !n.error
        ));
        let Some(Effect::Call { method, label, .. }) = ny.key(&d, &t2, "t_1", &key('t')) else {
            panic!("verify")
        };
        assert_eq!(
            (method, label.as_str()),
            ("task.verify", "重验「复现 bug」")
        );
        let Some(Effect::Call { method, .. }) = ny.key(&d, &t2, "t_1", &key('x')) else {
            panic!("dismiss")
        };
        assert_eq!(method, "ask.dismiss");
        t2.phase = "draft".into();
        assert!(matches!(
            ny.key(&d, &t2, "t_1", &key('t')),
            Some(Effect::Notice(n)) if n.error
        ));
        // Answering keeps the question in view; the hint is a placeholder (#177).
        t2.phase = "active".into();
        ny.key(&d, &t2, "t_1", &key('a'));
        let out = screen(&ny, &d, &t2, 50, 6);
        assert!(
            out.contains("lint broke") && out.contains(">  enter 发送"),
            "{out}"
        );
    }

    #[test]
    fn i_messages_the_live_agent_or_else_captain() {
        let mut d = data(vec![]);
        let t4 = d.node("t_4").unwrap().clone();
        let mut ny = NeedsYou::default();
        assert_eq!(ny.key(&d, &t4, "t_4", &key('i')), Some(Effect::None));
        for c in "先导入".chars() {
            ny.key(&d, &t4, "t_4", &key(c));
        }
        assert!(screen(&ny, &d, &t4, 40, 3).contains("> 先导入"));
        let Some(Effect::Call { method, params, .. }) =
            ny.key(&d, &t4, "t_4", &code(KeyCode::Enter))
        else {
            panic!("send")
        };
        assert_eq!(method, "captain.send");
        assert_eq!(params["text"], "[关于任务「Wiki」(t_4)] 先导入");
        d.nodes[3].current_run_id = Some("r_9".into());
        d.runs.insert(
            "r_9".into(),
            Run {
                id: "r_9".into(),
                ..Run::default()
            },
        );
        let t4 = d.node("t_4").unwrap().clone();
        ny.key(&d, &t4, "t_4", &key('i'));
        ny.key(&d, &t4, "t_4", &key('x'));
        let Some(Effect::Call { method, .. }) = ny.key(&d, &t4, "t_4", &code(KeyCode::Enter))
        else {
            panic!("send")
        };
        assert_eq!(method, "run.send");
    }

    #[test]
    fn verdicts_read_like_the_tree() {
        use crate::panel::model::Verdict;
        let mut n = node("t_1", None, "x");
        n.verdict = Some(Verdict {
            stage: "commands".into(),
            result: "fail".into(),
            ..Verdict::default()
        });
        assert_eq!(verdict_text(&n).as_deref(), Some("FAIL 检查"));
        n.verdict = Some(Verdict {
            stage: "review".into(),
            result: "partial".into(),
            passed: Some(10),
            total: Some(12),
        });
        assert_eq!(verdict_text(&n).as_deref(), Some("PARTIAL 10/12"));
        n.verdict = None;
        assert_eq!(verdict_text(&n), None);
    }
}
