//! The trial tab of the task page (M5, TECH_DESIGN §21): the selected leaf's model trials, the
//! variants side by side (outcome, verdict, cost, time, turns, asks, diff size), ★ pick with a
//! reason, and a diff of one variant against its base or against another (§19.2).
//!
//! It also launches trials (§21.3 "Eval"): with the default preset, another preset or variants
//! typed by hand. The dry-run estimate comes first, and a trial that would go over its budget or
//! today's remaining allowance is refused here, before the daemon is asked.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use captain_protocol::{CaptainError, ErrorCode};
use crossterm::event::{KeyCode, KeyEvent};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph, Wrap};
use serde::Deserialize;
use serde_json::{Value, json};
use unicode_width::UnicodeWidthStr;

use super::tree::usd;
use super::{Cx, Effect, Mouse, View, dim};
use crate::panel::sidebar::fit;

/// A trial's state moves with run events: refresh it at most this often.
const STALE: Duration = Duration::from_secs(3);
/// Presets and today's spend change rarely; a launch refreshes them anyway.
const PRESETS_STALE: Duration = Duration::from_secs(30);
/// §21.4: more variants than this are refused by the daemon.
const MAX_VARIANTS: usize = 4;

/// The tab's title; the tree menu's Eval items open it by this name.
pub const TITLE: &str = "试验";

mod actions;
mod data;
mod draw;
mod launch;
mod leaves;
#[cfg(test)]
mod tests;

pub use data::{DiffStat, Estimate, Preset, Presets, Spec, TrialItem, TrialView, Variant, Verify};
use data::{
    best, daemon_refusal, diff_label, duration, leaf, model_effort, outcome_label, parse, short,
    split_variants, state_label, verdict_label,
};

/// A launch waiting on its estimate, then on ⏎.
#[derive(Debug, Clone, PartialEq)]
struct Launch {
    task: String,
    spec: Spec,
    estimate: Option<Estimate>,
    /// Why it can't run (the daemon said so, or the estimate is over a limit).
    refused: Option<String>,
}

/// A variant list typed by hand, collected one prompt at a time.
#[derive(Debug, Clone, Default, PartialEq)]
struct Custom {
    variants: Vec<String>,
    verifier: Option<String>,
}

/// The most files a variant diff reads one by one; the rest are listed by name.
const DIFF_FILES: usize = 20;

#[derive(Debug, Clone, PartialEq)]
struct Parts {
    title: String,
    /// `M path  +3 −0` per file, the overlay's head.
    head: Vec<String>,
    want: usize,
    got: BTreeMap<usize, Vec<String>>,
}

#[derive(Debug, Default)]
pub struct TrialTab {
    /// Trials per task, oldest first (ids are uuidv7: they sort by time).
    lists: BTreeMap<String, Vec<TrialItem>>,
    shown: BTreeMap<String, TrialView>,
    /// A diff being read file by file (trial.diff, like code.diff, gives a whole patch only
    /// per path): the overlay opens once every file is in.
    parts: Option<Parts>,
    /// The params of the last trial.diff asked for, which each file's read repeats with a path.
    diff_params: Value,
    /// The trial shown per task, when the person moved off the newest one.
    chosen: BTreeMap<String, String>,
    /// A fetch for the task is out since then (or answered, for `STALE` if its answer is lost).
    asked: BTreeMap<String, Instant>,
    /// Tasks whose state moved while their fetch was out: fetched again when it is answered, so
    /// the last change of a burst (a worker ending) is never lost.
    due: std::collections::BTreeSet<String>,
    failed: Option<String>,
    presets: Option<Presets>,
    presets_asked: Option<Instant>,
    cursor: usize,
    /// A variant marked with `v`: the next `v` diffs the two.
    marked: Option<u32>,
    /// `s` pressed once on this trial.
    stop_armed: Option<String>,
    launch: Option<Launch>,
    /// The preset chooser (`p`): index into the names, then "custom" as the last row.
    chooser: Option<usize>,
    custom: Option<Custom>,
    /// Row y → variant index (leaf index on a parent), from the last draw.
    hits: Vec<(u16, usize)>,
    /// On a parent: the leaf the cursor is on.
    leaf_cursor: usize,
}

impl TrialTab {
    /// The trial shown for `task`: the one picked with `[`/`]`, else the newest.
    fn current(&self, task: &str) -> Option<&TrialItem> {
        let list = self.lists.get(task)?;
        self.chosen
            .get(task)
            .and_then(|c| list.iter().find(|t| &t.id == c))
            .or_else(|| list.last())
    }

    fn view_of(&self, task: &str) -> Option<&TrialView> {
        self.current(task).and_then(|t| self.shown.get(&t.id))
    }

    fn fetch_list(&mut self, task: &str, now: Instant) -> Effect {
        self.asked.insert(task.to_owned(), now);
        Effect::Fetch {
            tag: format!("list:{task}"),
            method: "trial.list",
            params: json!({"taskId": task}),
        }
    }

    fn fetch_show(id: &str) -> Effect {
        Effect::Fetch {
            tag: format!("show:{id}"),
            method: "trial.show",
            params: json!({"trialId": id}),
        }
    }

    fn fetch_presets(&mut self, now: Instant) -> Effect {
        self.presets_asked = Some(now);
        Effect::Fetch {
            tag: "presets".into(),
            method: "trial.presets",
            params: json!({}),
        }
    }
}

impl View for TrialTab {
    fn title(&self) -> &'static str {
        TITLE
    }

    fn idle(&self) -> bool {
        self.launch.is_none() && self.chooser.is_none()
    }

    fn draw(&mut self, f: &mut Frame<'_>, area: Rect, cx: &Cx<'_>) {
        let title = cx.sel_node().map_or(String::new(), |n| n.title.clone());
        let block = Block::default()
            .borders(Borders::BOTTOM)
            .title(format!(" 试验 · {title} "));
        let inner = block.inner(area);
        f.render_widget(block, area);
        self.hits.clear();
        let msg = |f: &mut Frame<'_>, s: String| {
            f.render_widget(
                Paragraph::new(s).style(dim()).wrap(Wrap { trim: false }),
                inner,
            );
        };
        if let Some(e) = &self.failed {
            msg(f, format!("读不了试验：{e}"));
        } else if !leaf(cx) {
            self.draw_leaves(f, inner, cx);
        } else if let Some(t) = self.view_of(cx.sel).cloned() {
            self.draw_trial(f, inner, cx, &t);
        } else if self.lists.contains_key(cx.sel) {
            let default = self
                .presets
                .as_ref()
                .and_then(Presets::default_name)
                .unwrap_or_else(|| "默认预设".into());
            msg(
                f,
                format!(
                    "这个任务还没跑过试验。\n\n同一个任务交给几个模型 / effort 各跑一遍，按同一套验收比较，再选一个。\n\ne 用「{default}」跑  p 选预设  E 自定义变体"
                ),
            );
        } else {
            msg(f, "读取中…".into());
        }
        if let Some(l) = self.launch.clone() {
            self.draw_launch(f, inner, &l, cx);
        } else if let Some(i) = self.chooser {
            self.draw_chooser(f, inner, i);
        }
    }

    fn key(&mut self, key: &KeyEvent, cx: &Cx<'_>) -> Effect {
        if self.launch.is_some() {
            return self.launch_key(key);
        }
        if self.chooser.is_some() {
            return self.chooser_key(key, cx);
        }
        if !leaf(cx) {
            return self.leaves_key(key, cx);
        }
        let armed = self.stop_armed.take();
        let count = self.view_of(cx.sel).map_or(0, |t| t.variants.len());
        match key.code {
            KeyCode::Up | KeyCode::Char('k') => self.cursor = self.cursor.saturating_sub(1),
            KeyCode::Down | KeyCode::Char('j') => {
                self.cursor = (self.cursor + 1).min(count.saturating_sub(1));
            }
            KeyCode::Char('e') => return self.eval("eval", cx),
            KeyCode::Char('p') => return self.eval("presets", cx),
            KeyCode::Char('E') => return self.eval("custom", cx),
            KeyCode::Char('u') => {
                return Effect::Many(vec![
                    self.fetch_list(cx.sel, Instant::now()),
                    self.fetch_presets(Instant::now()),
                ]);
            }
            KeyCode::Char('[') => return self.other_trial(cx, false),
            KeyCode::Char(']') => return self.other_trial(cx, true),
            _ => return self.variant_key(key, cx, armed.as_deref()),
        }
        Effect::None
    }

    fn hints(&self, cx: &Cx<'_>) -> Vec<String> {
        if self.launch.is_some() || self.chooser.is_some() {
            return vec!["⏎ 确定".into(), "Esc 取消".into()];
        }
        if !leaf(cx) {
            return [
                "↑↓ 选叶子任务",
                "⏎ 打开它的试验",
                "e 直接跑默认预设",
                "p 预设",
                "E 自定义",
            ]
            .map(String::from)
            .to_vec();
        }
        let mut out = Vec::new();
        if let Some(t) = self.view_of(cx.sel) {
            out.extend(["↑↓ 选变体".into(), "⏎ diff".into(), "v 两个比".into()]);
            if t.state == "running" {
                out.push("s 停".into());
            } else {
                out.push("* 选它".into());
            }
            if self.lists.get(cx.sel).is_some_and(|l| l.len() > 1) {
                out.push("[ ] 换一次".into());
            }
        }
        out.extend(["e 跑默认预设".into(), "p 预设".into(), "E 自定义".into()]);
        out
    }

    fn mouse(&mut self, m: Mouse, _x: u16, y: u16, cx: &Cx<'_>) -> Effect {
        let Some(i) = self.hits.iter().find(|(r, _)| *r == y).map(|(_, i)| *i) else {
            return Effect::None;
        };
        if !leaf(cx) {
            return self.click_leaf(i, cx, m == Mouse::Double);
        }
        self.cursor = i;
        if m == Mouse::Double
            && let Some(t) = self.view_of(cx.sel).cloned()
            && let Some(v) = t.variants.get(i)
        {
            return self.diff(&t, v.variant, None);
        }
        Effect::None
    }

    fn changed(&mut self, cx: &Cx<'_>) -> Effect {
        let now = Instant::now();
        let mut out = Vec::new();
        if self
            .presets_asked
            .is_none_or(|t| now.duration_since(t) >= PRESETS_STALE)
        {
            out.push(self.fetch_presets(now));
        }
        let fresh = self
            .asked
            .get(cx.sel)
            .is_some_and(|t| now.duration_since(*t) < STALE);
        if leaf(cx) && !fresh {
            out.push(self.fetch_list(cx.sel, now));
        } else if leaf(cx) {
            self.due.insert(cx.sel.to_owned());
        }
        Effect::Many(out)
    }

    fn reply(&mut self, tag: &str, result: Result<Value, CaptainError>, cx: &Cx<'_>) -> Effect {
        if let Some(task) = tag.strip_prefix("list:") {
            #[derive(Deserialize)]
            struct List {
                items: Vec<TrialItem>,
            }
            return match result.and_then(parse::<List>) {
                Ok(mut l) => {
                    self.failed = None;
                    l.items.sort_by(|a, b| a.id.cmp(&b.id));
                    self.lists.insert(task.to_owned(), l.items);
                    self.current(task)
                        .map(|t| t.id.clone())
                        .map_or(Effect::None, |id| Self::fetch_show(&id))
                }
                Err(e) => {
                    self.failed = Some(e.body.message);
                    Effect::None
                }
            };
        }
        if tag.starts_with("show:") {
            if let Ok(t) = result.and_then(parse::<TrialView>) {
                let task = t.task.clone();
                self.shown.insert(t.trial.clone(), t);
                // The answer is in: the next change fetches at once.
                self.asked.remove(&task);
                if self.due.remove(&task) {
                    return self.fetch_list(&task, Instant::now());
                }
            }
            return Effect::None;
        }
        if tag == "presets" {
            if let Ok(p) = result.and_then(parse::<Presets>) {
                self.presets = Some(p);
            }
            // A default-preset launch that waited for the presets goes on now.
            if let Some(l) = &self.launch
                && l.spec == Spec::Preset(String::new())
            {
                let task = l.task.clone();
                if let Some(n) = self.presets.as_ref().and_then(Presets::default_name) {
                    return self.start(&task, Spec::Preset(n));
                }
                self.launch = None;
                return Effect::error(vec![
                    "没有配置试验预设（config.json 的 trials.presets）".into(),
                ]);
            }
            return Effect::None;
        }
        if matches!(tag, "estimate" | "started" | "stopped" | "picked") {
            return self.answered(tag, result, cx);
        }
        if let Some(which) = tag.strip_prefix("diff:") {
            return match result {
                Ok(v) => self.diff_answer(which, &v),
                Err(e) => Effect::error(vec![format!("看不了 diff：{}", e.body.message)]),
            };
        }
        if let Some(i) = tag
            .strip_prefix("part:")
            .and_then(|i| i.parse::<usize>().ok())
        {
            return self.part_answer(i, result);
        }
        Effect::None
    }

    fn prompted(&mut self, tag: &str, text: String, cx: &Cx<'_>) -> Effect {
        if let Some(rest) = tag.strip_prefix("pick:") {
            let Some((trial, variant)) = rest.rsplit_once(':') else {
                return Effect::None;
            };
            let Ok(variant) = variant.parse::<u32>() else {
                return Effect::None;
            };
            if text.trim().is_empty() {
                return Effect::error(vec!["选一个变体要写理由（进事件表和任务日志）".into()]);
            }
            return Effect::Call {
                label: format!("选 #{variant}"),
                method: "trial.pick",
                params: json!({"trialId": trial, "variant": variant, "reason": text.trim()}),
                confirmed: true,
                then: Some("picked".into()),
            };
        }
        match tag {
            "variants" => {
                let v = split_variants(&text);
                if v.is_empty() || v.len() > MAX_VARIANTS {
                    self.custom = None;
                    return Effect::error(vec![format!(
                        "变体要 1 到 {MAX_VARIANTS} 个，像 opus:high,sonnet:medium"
                    )]);
                }
                self.custom = Some(Custom {
                    variants: v,
                    verifier: None,
                });
                let initial = self
                    .presets
                    .as_ref()
                    .and_then(|p| p.default_name().and_then(|n| p.presets.get(&n).cloned()))
                    .and_then(|p| p.verifier)
                    .unwrap_or_default();
                Effect::Prompt {
                    label: "verifier 模型（空 = 默认）".into(),
                    tag: "verifier".into(),
                    initial,
                }
            }
            "verifier" => {
                if let Some(c) = &mut self.custom {
                    let t = text.trim();
                    c.verifier = (!t.is_empty()).then(|| t.to_owned());
                }
                let initial = self
                    .presets
                    .as_ref()
                    .and_then(|p| p.default_name().and_then(|n| p.presets.get(&n).cloned()))
                    .and_then(|p| p.budget_usd)
                    .map(|b| b.to_string())
                    .unwrap_or_default();
                Effect::Prompt {
                    label: "整个试验的预算（美元，必填）".into(),
                    tag: "budget".into(),
                    initial,
                }
            }
            "budget" => {
                let Some(c) = self.custom.take() else {
                    return Effect::None;
                };
                match text.trim().trim_start_matches('$').parse::<f64>() {
                    Ok(b) if b > 0.0 && b.is_finite() => self.start(
                        cx.sel,
                        Spec::Custom {
                            variants: c.variants,
                            verifier: c.verifier,
                            budget: b,
                        },
                    ),
                    _ => Effect::error(vec!["预算要一个正数，比如 5".into()]),
                }
            }
            _ => Effect::None,
        }
    }

    /// The cursor variant's run: the pane under the page follows the row, live or replayed
    /// (M5 acceptance 12/19: it showed the task's last run whichever row was selected).
    fn agent_run(&self, cx: &Cx<'_>) -> Option<String> {
        let trial = self.view_of(cx.sel)?;
        let cur = self.cursor.min(trial.variants.len().saturating_sub(1));
        trial.variants.get(cur)?.run.clone()
    }

    fn command(&mut self, cmd: &str, cx: &Cx<'_>) -> Effect {
        self.eval(cmd, cx)
    }
}
