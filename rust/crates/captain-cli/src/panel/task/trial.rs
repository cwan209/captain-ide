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

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Estimate {
    /// One per variant, in order; null where there is no history to go by.
    pub per_variant_usd: Vec<Option<f64>>,
    /// Null when no variant has history (`basis: none`).
    pub total_usd: Option<f64>,
    pub samples: u32,
    pub basis: String,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Verify {
    pub commands: Option<String>,
    pub verdict: Option<String>,
    pub passed: Option<u32>,
    pub total: Option<u32>,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct DiffStat {
    pub files: u32,
    pub insertions: u32,
    pub deletions: u32,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Variant {
    pub variant: u32,
    pub model: String,
    pub effort: Option<String>,
    pub run: Option<String>,
    pub outcome: String,
    pub verify: Option<Verify>,
    pub cost_usd: Option<f64>,
    pub duration_sec: Option<f64>,
    pub turns: Option<u32>,
    pub asks: Option<u32>,
    pub diff: Option<DiffStat>,
    pub branch: Option<String>,
}

/// `trial.show`'s result, the §21.3 JSON.
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct TrialView {
    pub trial: String,
    pub task: String,
    pub state: String,
    pub budget_usd: f64,
    pub spent_usd: f64,
    pub verifier: String,
    pub variants: Vec<Variant>,
    pub picked_variant: Option<u32>,
    pub pick_reason: Option<String>,
}

/// A row of `trial.list`: only what the tab needs to choose one.
#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct TrialItem {
    pub id: String,
    pub state: String,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Preset {
    pub variants: Vec<String>,
    pub verifier: Option<String>,
    pub budget_usd: Option<f64>,
}

/// `trial.presets`: the config's presets and what is left of today's allowance.
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Presets {
    pub default_preset: Option<String>,
    pub presets: BTreeMap<String, Preset>,
    pub daily_budget_usd: Option<f64>,
    pub spent_today_usd: Option<f64>,
    pub remaining_usd: Option<f64>,
}

impl Presets {
    fn default_name(&self) -> Option<String> {
        self.default_preset
            .clone()
            .filter(|p| self.presets.contains_key(p))
            .or_else(|| self.presets.keys().next().cloned())
    }
}

/// What a launch runs.
#[derive(Debug, Clone, PartialEq)]
pub enum Spec {
    Preset(String),
    Custom {
        variants: Vec<String>,
        verifier: Option<String>,
        budget: f64,
    },
}

impl Spec {
    fn params(&self, task: &str) -> Value {
        match self {
            Self::Preset(name) => json!({"taskId": task, "preset": name}),
            Self::Custom {
                variants,
                verifier,
                budget,
            } => {
                let mut p = json!({"taskId": task, "variants": variants, "budgetUsd": budget});
                if let (Some(v), Some(o)) = (verifier, p.as_object_mut()) {
                    o.insert("verifier".into(), json!(v));
                }
                p
            }
        }
    }
}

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
    asked: BTreeMap<String, Instant>,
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
    /// Row y → variant index, from the last draw.
    hits: Vec<(u16, usize)>,
}

fn leaf(cx: &Cx<'_>) -> bool {
    cx.data.children(cx.sel).next().is_none()
}

fn parse<T: for<'de> Deserialize<'de>>(v: Value) -> Result<T, CaptainError> {
    serde_json::from_value(v).map_err(|e| CaptainError::new(ErrorCode::Internal, e.to_string()))
}

/// `opus:high`, or the model alone.
fn model_effort(v: &Variant) -> String {
    match &v.effort {
        Some(e) if !e.is_empty() => format!("{}:{e}", v.model),
        _ => v.model.clone(),
    }
}

fn outcome_label(o: &str) -> &'static str {
    match o {
        "running" => "运行中",
        "finished" => "完成",
        "failed" => "失败",
        "over_budget" => "超预算",
        "stopped" => "已停",
        "asked" => "等你",
        _ => "—",
    }
}

fn state_label(s: &str) -> &'static str {
    match s {
        "running" => "运行中",
        "done" => "跑完了，待选",
        "stopped" => "已停",
        "picked" => "已选",
        _ => "—",
    }
}

/// `通过 12/12`, `部分 10/12`, `命令挂`, or `—` before the verifier has spoken.
fn verdict_label(v: Option<&Verify>) -> (String, Style) {
    let Some(v) = v else {
        return ("—".into(), dim());
    };
    if v.commands.as_deref() == Some("fail") {
        return ("命令挂".into(), Style::default().fg(Color::Red));
    }
    let count = match (v.passed, v.total) {
        (Some(p), Some(t)) => format!(" {p}/{t}"),
        _ => String::new(),
    };
    match v.verdict.as_deref() {
        Some("pass") => (format!("通过{count}"), Style::default().fg(Color::Green)),
        Some("partial") => (format!("部分{count}"), Style::default().fg(Color::Yellow)),
        Some("fail") => (format!("不过{count}"), Style::default().fg(Color::Red)),
        _ => ("—".into(), dim()),
    }
}

/// `14m`, `52s`, `1h05`.
fn duration(sec: Option<f64>) -> String {
    let Some(s) = sec else {
        return "—".into();
    };
    // Whole seconds are plenty for a column a few cells wide.
    let s = s.max(0.0).round();
    if s < 60.0 {
        format!("{s:.0}s")
    } else if s < 3600.0 {
        format!("{:.0}m", (s / 60.0).floor())
    } else {
        let m = (s / 60.0).floor();
        format!("{:.0}h{:02.0}", (m / 60.0).floor(), m % 60.0)
    }
}

fn diff_label(d: Option<&DiffStat>) -> String {
    d.map_or_else(
        || "—".into(),
        |d| format!("{}f +{} −{}", d.files, d.insertions, d.deletions),
    )
}

/// The variant to suggest: the cheapest whose verdict passed (the rule §21.3 gives as an example).
fn best(t: &TrialView) -> Option<u32> {
    t.variants
        .iter()
        .filter(|v| {
            v.outcome == "finished"
                && v.verify
                    .as_ref()
                    .is_some_and(|x| x.verdict.as_deref() == Some("pass"))
        })
        .min_by(|a, b| {
            a.cost_usd
                .unwrap_or(f64::MAX)
                .total_cmp(&b.cost_usd.unwrap_or(f64::MAX))
        })
        .map(|v| v.variant)
}

/// Variants typed as `opus:high, sonnet:medium` (commas or spaces).
fn split_variants(s: &str) -> Vec<String> {
    s.split([',', ' ', '，'])
        .map(str::trim)
        .filter(|x| !x.is_empty())
        .map(str::to_owned)
        .collect()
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

    /// Runs a command another tab sent: the tree menu's Eval items.
    fn eval(&mut self, cmd: &str, cx: &Cx<'_>) -> Effect {
        if !leaf(cx) {
            return Effect::error(vec![
                "只能对叶子任务跑试验：有子任务的任务组合太多（§21.4）".into(),
            ]);
        }
        match cmd {
            "presets" => {
                self.chooser = Some(0);
                if self.presets.is_none() {
                    return self.fetch_presets(Instant::now());
                }
                Effect::None
            }
            "custom" => self.ask_variants(),
            _ => {
                let name = cmd
                    .strip_prefix("eval:")
                    .map(str::to_owned)
                    .or_else(|| self.presets.as_ref().and_then(Presets::default_name));
                match name {
                    Some(n) => self.start(cx.sel, Spec::Preset(n)),
                    None if self.presets.is_none() => {
                        // Presets not read yet: read them, then launch the default.
                        self.launch = Some(Launch {
                            task: cx.sel.to_owned(),
                            spec: Spec::Preset(String::new()),
                            estimate: None,
                            refused: None,
                        });
                        self.fetch_presets(Instant::now())
                    }
                    None => Effect::error(vec![
                        "没有配置试验预设（config.json 的 trials.presets）".into(),
                    ]),
                }
            }
        }
    }

    fn ask_variants(&mut self) -> Effect {
        let initial = self
            .presets
            .as_ref()
            .and_then(|p| p.default_name().and_then(|n| p.presets.get(&n).cloned()))
            .map(|p| p.variants.join(","))
            .unwrap_or_default();
        self.custom = Some(Custom::default());
        Effect::Prompt {
            label: format!("变体（模型:effort，逗号隔开，最多 {MAX_VARIANTS} 个）"),
            tag: "variants".into(),
            initial,
        }
    }

    /// Asks the daemon for the estimate; ⏎ on the card then starts it.
    fn start(&mut self, task: &str, spec: Spec) -> Effect {
        let params = spec.params(task);
        self.launch = Some(Launch {
            task: task.to_owned(),
            spec,
            estimate: None,
            refused: None,
        });
        // A dry run of trial.start is the estimate (§21.3 `--dry-run`): no worktree, no spend.
        Effect::Preview {
            tag: "estimate".into(),
            method: "trial.start",
            params,
        }
    }

    /// The budget a launch would spend: the one typed, else its preset's.
    fn budget_of(&self, spec: &Spec) -> Option<f64> {
        match spec {
            Spec::Custom { budget, .. } => Some(*budget),
            Spec::Preset(n) => self
                .presets
                .as_ref()
                .and_then(|p| p.presets.get(n))
                .and_then(|p| p.budget_usd),
        }
    }

    /// Why a launch with this estimate must not run, if it must not (§21.3: over the preset's
    /// budget or today's remaining allowance).
    fn refusal(&self, spec: &Spec, e: &Estimate) -> Option<String> {
        let budget = self.budget_of(spec);
        if let (Some(b), Some(total)) = (budget, e.total_usd)
            && total > b
        {
            return Some(format!(
                "预估 {} 超过预算 {}，不跑",
                usd(total, true),
                usd(b, false)
            ));
        }
        let remaining = self.presets.as_ref().and_then(|p| p.remaining_usd)?;
        // The budget is what the trial may spend: that much has to be left.
        let need = budget.or(e.total_usd)?;
        (need > remaining).then(|| {
            format!(
                "24 小时内的实验额度只剩 {}，这次要 {}，不跑",
                usd(remaining, false),
                usd(need, false)
            )
        })
    }

    fn launch_key(&mut self, k: &KeyEvent) -> Effect {
        let Some(l) = &self.launch else {
            return Effect::None;
        };
        match k.code {
            KeyCode::Esc | KeyCode::Char('q') => {
                self.launch = None;
                Effect::None
            }
            KeyCode::Enter if l.estimate.is_some() && l.refused.is_none() => {
                let params = l.spec.params(&l.task);
                self.launch = None;
                Effect::Call {
                    label: "开始试验".into(),
                    method: "trial.start",
                    params,
                    confirmed: true,
                    then: Some("started".into()),
                }
            }
            _ => Effect::None,
        }
    }

    /// The default preset first, so ⏎ right away runs it; the others; then variants typed by hand.
    fn chooser_rows(&self) -> Vec<String> {
        let default = self.presets.as_ref().and_then(Presets::default_name);
        let mut rows: Vec<String> = default.iter().cloned().collect();
        rows.extend(
            self.presets
                .iter()
                .flat_map(|p| p.presets.keys())
                .filter(|k| Some(*k) != default.as_ref())
                .cloned(),
        );
        rows.push("自定义…".into());
        rows
    }

    fn chooser_key(&mut self, k: &KeyEvent, cx: &Cx<'_>) -> Effect {
        let rows = self.chooser_rows();
        let Some(i) = self.chooser else {
            return Effect::None;
        };
        match k.code {
            KeyCode::Up | KeyCode::Char('k') => self.chooser = Some(i.saturating_sub(1)),
            KeyCode::Down | KeyCode::Char('j') => {
                self.chooser = Some((i + 1).min(rows.len().saturating_sub(1)));
            }
            KeyCode::Esc | KeyCode::Char('q') => self.chooser = None,
            KeyCode::Enter => {
                self.chooser = None;
                if i + 1 >= rows.len() {
                    return self.ask_variants();
                }
                if let Some(name) = rows.get(i) {
                    return self.start(cx.sel, Spec::Preset(name.clone()));
                }
            }
            _ => {}
        }
        Effect::None
    }

    fn diff(&mut self, t: &TrialView, a: u32, b: Option<u32>) -> Effect {
        let mut params = json!({"trialId": t.trial, "a": a});
        if let (Some(b), Some(o)) = (b, params.as_object_mut()) {
            o.insert("b".into(), json!(b));
        }
        self.parts = None;
        self.diff_params = params.clone();
        Effect::Fetch {
            tag: b.map_or_else(|| format!("diff:#{a}"), |b| format!("diff:#{a} ↔ #{b}")),
            method: "trial.diff",
            params,
        }
    }

    /// A trial.diff answer: the patch when it came whole, else one read per file.
    fn diff_answer(&mut self, which: &str, v: &Value) -> Effect {
        let title = format!("diff {which}");
        let cut = v.get("truncated").and_then(Value::as_bool) == Some(true);
        if let Some(patch) = v.get("patch").and_then(Value::as_str) {
            return Effect::Overlay {
                title: format!("{title}{}", if cut { " · 太长，已截断" } else { "" }),
                lines: patch.lines().map(str::to_owned).collect(),
                diff: true,
            };
        }
        let files: Vec<&Value> = v
            .get("files")
            .and_then(Value::as_array)
            .map(|a| a.iter().collect())
            .unwrap_or_default();
        if files.is_empty() {
            return Effect::Overlay {
                title,
                lines: vec!["（没有改动）".into()],
                diff: false,
            };
        }
        let path = |f: &Value| {
            f.get("path")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned()
        };
        let head: Vec<String> = files
            .iter()
            .map(|f| {
                let n = |k: &str| f.get(k).and_then(Value::as_u64).unwrap_or(0);
                format!("{}  +{} −{}", path(f), n("additions"), n("deletions"))
            })
            .collect();
        let base = self.diff_params.clone();
        let fetches: Vec<Effect> = files
            .iter()
            .take(DIFF_FILES)
            .enumerate()
            .map(|(i, f)| {
                let mut q = base.clone();
                if let Some(o) = q.as_object_mut() {
                    o.insert("path".into(), json!(path(f)));
                }
                Effect::Fetch {
                    tag: format!("part:{i}"),
                    method: "trial.diff",
                    params: q,
                }
            })
            .collect();
        self.parts = Some(Parts {
            title,
            head,
            want: fetches.len(),
            got: BTreeMap::new(),
        });
        Effect::Many(fetches)
    }

    fn part_answer(&mut self, i: usize, result: Result<Value, CaptainError>) -> Effect {
        let Some(p) = &mut self.parts else {
            return Effect::None;
        };
        let lines = match result {
            Ok(v) => v.get("patch").and_then(Value::as_str).map_or_else(
                || vec!["（二进制文件）".to_owned()],
                |t| t.lines().map(str::to_owned).collect(),
            ),
            Err(e) => vec![format!("（读不了：{}）", e.body.message)],
        };
        p.got.insert(i, lines);
        if p.got.len() < p.want {
            return Effect::None;
        }
        let Some(p) = self.parts.take() else {
            return Effect::None;
        };
        let mut lines = p.head;
        lines.push(String::new());
        for part in p.got.into_values() {
            lines.extend(part);
        }
        Effect::Overlay {
            title: p.title,
            lines,
            diff: true,
        }
    }

    fn pick(&self, t: &TrialView, v: &Variant) -> Effect {
        if t.state == "running" {
            return Effect::error(vec!["还有变体在跑：跑完（或 s 停掉）再选".into()]);
        }
        let _ = self;
        let initial = if best(t) == Some(v.variant) {
            "验收全过里最便宜的".to_owned()
        } else {
            String::new()
        };
        Effect::Prompt {
            label: format!("选 #{}（{}）的理由", v.variant, model_effort(v)),
            tag: format!("pick:{}:{}", t.trial, v.variant),
            initial,
        }
    }

    /// `[` / `]`: the task's previous or next trial.
    fn other_trial(&mut self, cx: &Cx<'_>, next: bool) -> Effect {
        let Some(list) = self.lists.get(cx.sel) else {
            return Effect::None;
        };
        let cur = self
            .current(cx.sel)
            .and_then(|c| list.iter().position(|x| x.id == c.id))
            .unwrap_or(0);
        let to = if next {
            (cur + 1).min(list.len().saturating_sub(1))
        } else {
            cur.saturating_sub(1)
        };
        let Some(id) = list.get(to).map(|x| x.id.clone()) else {
            return Effect::None;
        };
        self.chosen.insert(cx.sel.to_owned(), id.clone());
        self.cursor = 0;
        self.marked = None;
        Self::fetch_show(&id)
    }

    /// Keys that act on the variant under the cursor.
    fn variant_key(&mut self, key: &KeyEvent, cx: &Cx<'_>, armed: Option<&str>) -> Effect {
        let Some(trial) = self.view_of(cx.sel).cloned() else {
            return Effect::None;
        };
        let at = self.cursor.min(trial.variants.len().saturating_sub(1));
        let Some(var) = trial.variants.get(at).cloned() else {
            return Effect::None;
        };
        match key.code {
            KeyCode::Enter => self.diff(&trial, var.variant, None),
            KeyCode::Char('v') => match self.marked {
                Some(m) if m == var.variant => {
                    self.marked = None;
                    Effect::None
                }
                Some(m) => {
                    self.marked = None;
                    self.diff(&trial, m, Some(var.variant))
                }
                None => {
                    self.marked = Some(var.variant);
                    Effect::info(format!(
                        "已标记 #{}：移到另一个变体再按 v 看两者的 diff",
                        var.variant
                    ))
                }
            },
            KeyCode::Char('*') => self.pick(&trial, &var),
            KeyCode::Char('s') if trial.state == "running" => {
                if armed == Some(trial.trial.as_str()) {
                    return Effect::Call {
                        label: format!("停止试验 {}", short(&trial.trial)),
                        method: "trial.stop",
                        params: json!({"trialId": trial.trial}),
                        confirmed: true,
                        then: Some("stopped".into()),
                    };
                }
                self.stop_armed = Some(trial.trial.clone());
                Effect::error(vec![
                    "停掉还在跑的变体（已花的钱不退）。再按 s 确认，别的键取消".into(),
                ])
            }
            _ => Effect::None,
        }
    }

    /// Answers to a launch, a stop or a pick.
    fn answered(&mut self, tag: &str, result: Result<Value, CaptainError>, cx: &Cx<'_>) -> Effect {
        if tag == "estimate" {
            #[derive(Deserialize)]
            struct Answer {
                estimate: Estimate,
            }
            let refusal = match &result {
                Ok(_) => None,
                Err(e) => Some(daemon_refusal(e)),
            };
            let est = result.and_then(parse::<Answer>).ok().map(|a| a.estimate);
            let refused = match (&est, &self.launch) {
                (Some(e), Some(l)) => self.refusal(&l.spec, e),
                _ => refusal,
            };
            if let Some(l) = &mut self.launch {
                l.estimate = est;
                l.refused = refused;
            }
            return Effect::None;
        }
        if tag == "started" {
            #[derive(Deserialize, Default)]
            #[serde(default)]
            struct Started {
                trial: Option<TrialItem>,
                ask: Option<Value>,
            }
            return match result {
                Ok(v) => {
                    let s: Started = serde_json::from_value(v).unwrap_or_default();
                    self.asked.remove(cx.sel);
                    self.presets_asked = None;
                    let mut out = vec![self.changed(cx)];
                    if let Some(t) = s.trial {
                        self.chosen.remove(cx.sel);
                        self.cursor = 0;
                        out.push(Effect::info(format!(
                            "试验 {} 开始了：每个变体一个 worktree，跑完在这里比较",
                            short(&t.id)
                        )));
                    } else if s.ask.is_some() {
                        out.push(Effect::info(
                            "超过 agent 的预算上限：已经发了一个 ask 等你批",
                        ));
                    }
                    Effect::Many(out)
                }
                Err(e) => Effect::error(vec![daemon_refusal(&e)]),
            };
        }
        if tag == "stopped" || tag == "picked" {
            return match result {
                Ok(v) => {
                    self.asked.remove(cx.sel);
                    let msg = if tag == "stopped" {
                        "试验停了".to_owned()
                    } else {
                        let branch = v.get("branch").and_then(Value::as_str).unwrap_or("");
                        format!("选好了：任务现在用 {branch}，其他变体的 worktree 已清理")
                    };
                    Effect::Many(vec![self.changed(cx), Effect::info(msg)])
                }
                Err(e) => Effect::error(vec![e.body.message]),
            };
        }
        Effect::None
    }

    fn draw_launch(&self, f: &mut Frame<'_>, area: Rect, l: &Launch, cx: &Cx<'_>) {
        let title = cx.data.node(&l.task).map_or("", |n| n.title.as_str());
        let mut lines: Vec<Line<'static>> = Vec::new();
        let (what, variants, verifier) = match &l.spec {
            Spec::Preset(n) => {
                let p = self.presets.as_ref().and_then(|p| p.presets.get(n));
                (
                    format!("预设 {n}"),
                    p.map(|p| p.variants.join("  ")).unwrap_or_default(),
                    p.and_then(|p| p.verifier.clone()),
                )
            }
            Spec::Custom {
                variants, verifier, ..
            } => ("自定义".into(), variants.join("  "), verifier.clone()),
        };
        lines.push(Line::styled(
            fit(&format!("Eval「{title}」· {what}"), area.width as usize),
            Style::default().add_modifier(Modifier::BOLD),
        ));
        if !variants.is_empty() {
            lines.push(Line::raw(format!("变体  {variants}")));
        }
        lines.push(Line::raw(format!(
            "验收  {}（每个变体同一个 verifier）",
            verifier.unwrap_or_else(|| "默认".into())
        )));
        if let Some(b) = self.budget_of(&l.spec) {
            lines.push(Line::raw(format!("预算  {}", usd(b, false))));
        }
        match &l.estimate {
            None if l.refused.is_none() => lines.push(Line::styled("预估中…", dim())),
            None => {}
            Some(e) => match e.total_usd {
                Some(total) if e.basis == "history" => {
                    let each: Vec<String> = e
                        .per_variant_usd
                        .iter()
                        .map(|x| x.map_or_else(|| "?".into(), |x| usd(x, true)))
                        .collect();
                    lines.push(Line::raw(format!(
                        "预估  {}（各变体 {}，按历史 {} 次同尺寸任务）",
                        usd(total, true),
                        each.join(" / "),
                        e.samples
                    )));
                }
                _ => lines.push(Line::raw("预估  没有历史数据，估不了：最多花到预算为止")),
            },
        }
        if let Some(p) = &self.presets
            && let Some(r) = p.remaining_usd
        {
            lines.push(Line::styled(
                format!(
                    "最近 24 小时已花 {}，还剩 {}",
                    usd(p.spent_today_usd.unwrap_or(0.0), false),
                    usd(r, false)
                ),
                dim(),
            ));
        }
        lines.push(Line::raw(""));
        if let Some(r) = &l.refused {
            lines.push(Line::styled(r.clone(), Style::default().fg(Color::Red)));
            lines.push(Line::styled("Esc 关", dim()));
        } else if l.estimate.is_some() {
            lines.push(Line::styled(
                "⏎ 开始  Esc 取消",
                Style::default().fg(Color::Cyan),
            ));
        }
        let h = u16::try_from(lines.len() + 2)
            .unwrap_or(area.height)
            .min(area.height);
        let r = Rect::new(area.x, area.y, area.width, h);
        f.render_widget(Clear, r);
        f.render_widget(
            Paragraph::new(lines)
                .wrap(Wrap { trim: false })
                .block(Block::default().borders(Borders::ALL).title(" 发起试验 ")),
            r,
        );
    }

    fn draw_chooser(&self, f: &mut Frame<'_>, area: Rect, sel: usize) {
        let rows = self.chooser_rows();
        let default = self.presets.as_ref().and_then(Presets::default_name);
        let lines: Vec<Line<'static>> = rows
            .iter()
            .enumerate()
            .map(|(i, name)| {
                let p = self.presets.as_ref().and_then(|p| p.presets.get(name));
                let mut text = name.clone();
                if default.as_deref() == Some(name.as_str()) {
                    text.push_str("（默认）");
                }
                if let Some(p) = p {
                    text.push_str("  ");
                    text.push_str(&p.variants.join(" "));
                    if let Some(b) = p.budget_usd {
                        text.push_str("  ");
                        text.push_str(&usd(b, false));
                    }
                }
                let style = if i == sel {
                    Style::default().add_modifier(Modifier::REVERSED)
                } else {
                    Style::default()
                };
                Line::styled(format!(" {} ", fit(&text, area.width as usize)), style)
            })
            .collect();
        let h = u16::try_from(lines.len() + 2)
            .unwrap_or(area.height)
            .min(area.height);
        let r = Rect::new(area.x, area.y, area.width, h);
        f.render_widget(Clear, r);
        f.render_widget(
            Paragraph::new(lines).block(Block::default().borders(Borders::ALL).title(" 选预设 ")),
            r,
        );
    }

    fn draw_trial(&mut self, frame: &mut Frame<'_>, area: Rect, cx: &Cx<'_>, trial: &TrialView) {
        let mut top = self.draw_head(frame, area, cx, trial);
        top += 1;
        let rows = Rect::new(area.x, top, area.width, area.bottom().saturating_sub(top));
        top += self.draw_rows(frame, rows, trial);
        let cur = self.cursor.min(trial.variants.len().saturating_sub(1));
        if let Some(var) = trial.variants.get(cur)
            && top + 1 < area.bottom()
        {
            top += 1;
            draw_detail(
                frame,
                Rect::new(area.x, top, area.width, area.bottom() - top),
                trial,
                var,
            );
        }
    }

    /// The trial's state, spend and verifier, and its pick. Returns the row below it.
    fn draw_head(&self, frame: &mut Frame<'_>, area: Rect, cx: &Cx<'_>, trial: &TrialView) -> u16 {
        let count = self.lists.get(cx.sel).map_or(0, Vec::len);
        let at = self
            .lists
            .get(cx.sel)
            .and_then(|l| l.iter().position(|x| x.id == trial.trial))
            .map_or(0, |i| i + 1);
        let verifier = if trial.verifier.is_empty() {
            "—"
        } else {
            &trial.verifier
        };
        let mut head = vec![
            Span::styled(
                format!("{} · {}", short(&trial.trial), state_label(&trial.state)),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw(format!(
                " · 花了 {} / 预算 {} · 验收 {verifier}",
                usd(trial.spent_usd, false),
                usd(trial.budget_usd, false),
            )),
        ];
        if count > 1 {
            head.push(Span::styled(format!(" · 第 {at}/{count} 次"), dim()));
        }
        let mut row = area.y;
        frame.render_widget(
            Paragraph::new(Line::from(head)),
            Rect::new(area.x, row, area.width, 1),
        );
        row += 1;
        if let Some(p) = trial.picked_variant {
            let reason = trial.pick_reason.clone().unwrap_or_default();
            frame.render_widget(
                Paragraph::new(fit(&format!("★ 选了 #{p}：{reason}"), area.width as usize))
                    .style(Style::default().fg(Color::Yellow)),
                Rect::new(area.x, row, area.width, 1),
            );
            row += 1;
        }
        row
    }

    /// The side-by-side table, one variant a row. Returns the rows drawn.
    fn draw_rows(&mut self, frame: &mut Frame<'_>, area: Rect, trial: &TrialView) -> u16 {
        let width = area.width as usize;
        let header: String = ["#", "模型", "结果", "验收", "花费", "时间", "轮", "ask"]
            .iter()
            .zip(COLS)
            .map(|(h, w)| cell(h, w))
            .collect::<String>()
            + "改动";
        let mut row = area.y;
        if row >= area.bottom() {
            return 0;
        }
        frame.render_widget(
            Paragraph::new(format!("  {}", fit(&header, width.saturating_sub(2)))).style(dim()),
            Rect::new(area.x, row, area.width, 1),
        );
        row += 1;
        self.hits.clear();
        let suggest = best(trial);
        let cur = self.cursor.min(trial.variants.len().saturating_sub(1));
        for (i, var) in trial.variants.iter().enumerate() {
            if row >= area.bottom() {
                break;
            }
            self.hits.push((row, i));
            let mark = if trial.picked_variant == Some(var.variant) {
                "★"
            } else if self.marked == Some(var.variant) {
                "◆"
            } else {
                " "
            };
            let lead = if i == cur { "▸" } else { " " };
            let style = if i == cur {
                Style::default().add_modifier(Modifier::REVERSED)
            } else {
                Style::default()
            };
            let mut spans = vec![Span::raw(format!("{lead}{mark}"))];
            spans.extend(variant_cells(var, suggest == Some(var.variant)));
            frame.render_widget(
                Paragraph::new(Line::from(spans)).style(style),
                Rect::new(area.x, row, area.width, 1),
            );
            row += 1;
        }
        row - area.y
    }
}

/// Column widths: #, model:effort, outcome, verdict, cost, time, turns, asks; the diff takes the rest.
const COLS: [usize; 8] = [3, 15, 7, 11, 7, 5, 4, 4];

fn cell(s: &str, width: usize) -> String {
    let s = fit(s, width.saturating_sub(1));
    let pad = width.saturating_sub(s.width());
    format!("{s}{}", " ".repeat(pad))
}

fn variant_cells(var: &Variant, suggested: bool) -> Vec<Span<'static>> {
    let (verdict, vstyle) = verdict_label(var.verify.as_ref());
    let outcome_style = match var.outcome.as_str() {
        "failed" | "over_budget" => Style::default().fg(Color::Red),
        "asked" => Style::default().fg(Color::Yellow),
        "running" => Style::default().fg(Color::Cyan),
        _ => Style::default(),
    };
    let cost = var.cost_usd.map_or_else(|| "—".into(), |c| usd(c, false));
    let cost_style = if suggested {
        Style::default().fg(Color::Green)
    } else {
        Style::default()
    };
    let num = |x: Option<u32>| x.map_or_else(|| "—".into(), |x| x.to_string());
    vec![
        Span::raw(cell(&var.variant.to_string(), COLS[0])),
        Span::raw(cell(&model_effort(var), COLS[1])),
        Span::styled(cell(outcome_label(&var.outcome), COLS[2]), outcome_style),
        Span::styled(cell(&verdict, COLS[3]), vstyle),
        Span::styled(cell(&cost, COLS[4]), cost_style),
        Span::raw(cell(&duration(var.duration_sec), COLS[5])),
        Span::raw(cell(&num(var.turns), COLS[6])),
        Span::raw(cell(&num(var.asks), COLS[7])),
        Span::raw(diff_label(var.diff.as_ref())),
    ]
}

/// The cursor variant's detail: where its work is, and what the verifier said.
fn draw_detail(frame: &mut Frame<'_>, area: Rect, trial: &TrialView, var: &Variant) {
    let mut lines = vec![Line::styled(
        format!("#{} {}", var.variant, model_effort(var)),
        Style::default().add_modifier(Modifier::BOLD),
    )];
    if let Some(b) = &var.branch {
        lines.push(Line::raw(format!("分支  {b}")));
    }
    if let Some(r) = &var.run {
        lines.push(Line::raw(format!("run   {r}")));
    }
    if let Some(x) = &var.verify {
        lines.push(Line::raw(format!(
            "验收  命令 {} · 结论 {}",
            x.commands.as_deref().unwrap_or("—"),
            x.verdict.as_deref().unwrap_or("—")
        )));
    }
    if best(trial) == Some(var.variant) && trial.picked_variant.is_none() {
        lines.push(Line::styled(
            "验收全过里最便宜的（只是建议，* 才算选）",
            Style::default().fg(Color::Green),
        ));
    }
    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), area);
}

/// `tr_…1a2b3c4d`: the prefix and the last 8, as other ids are shown.
fn short(id: &str) -> String {
    match id.split_once('_') {
        Some((p, rest)) if rest.len() > 8 => {
            format!("{p}_{}", rest.get(rest.len() - 8..).unwrap_or(rest))
        }
        _ => id.to_owned(),
    }
}

impl View for TrialTab {
    fn title(&self) -> &'static str {
        TITLE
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
            msg(
                f,
                "有子任务的任务不做执行对比（§21.4），选一个叶子任务。".into(),
            );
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
                self.shown.insert(t.trial.clone(), t);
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

    fn command(&mut self, cmd: &str, cx: &Cx<'_>) -> Effect {
        self.eval(cmd, cx)
    }
}

/// What the daemon's refusal means here; the daily cap has its own reason (§21.4, exit 7).
fn daemon_refusal(e: &CaptainError) -> String {
    let data = e.body.data.as_ref();
    if data
        .and_then(|d| d.get("reason"))
        .and_then(Value::as_str)
        .is_some_and(|r| r == "daily_budget")
    {
        let left = data
            .and_then(|d| d.get("remainingUsd"))
            .and_then(Value::as_f64)
            .map_or(String::new(), |r| format!("（还剩 {}）", usd(r, false)));
        return format!("24 小时内的实验额度用完了{left}，不跑");
    }
    format!("daemon 不让跑：{}", e.body.message)
}

#[cfg(test)]
mod tests {
    use super::super::testing::{code, key, screen};
    use super::super::tests::data;
    use super::*;
    use crate::panel::model::Data;
    use crate::panel::sidebar::Notice;

    fn presets() -> Value {
        json!({
            "defaultPreset": "quick",
            "presets": {
                "quick": {"variants": ["opus:high", "sonnet:high", "sonnet:medium"],
                          "verifier": "sonnet", "budgetUsd": 5},
                "cheap": {"variants": ["sonnet:medium", "haiku:high"], "verifier": "sonnet",
                          "budgetUsd": 2}
            },
            "dailyBudgetUsd": 30, "agentMaxBudgetUsd": 5, "spentTodayUsd": 4, "remainingUsd": 26
        })
    }

    fn shown() -> Value {
        json!({
            "trial": "tr_0193aaaa00007000800000000000beef", "task": "t_2", "state": "done",
            "budgetUsd": 6, "spentUsd": 4.12, "verifier": "sonnet",
            "variants": [
                {"variant": 1, "model": "opus", "effort": "high", "run": "r_51",
                 "outcome": "finished",
                 "verify": {"commands": "pass", "verdict": "pass", "passed": 12, "total": 12},
                 "costUsd": 2.31, "durationSec": 840, "turns": 23, "asks": 0,
                 "diff": {"files": 6, "insertions": 210, "deletions": 34},
                 "branch": "captain/t_2-try-1"},
                {"variant": 2, "model": "sonnet", "effort": "high", "run": "r_52",
                 "outcome": "finished",
                 "verify": {"commands": "pass", "verdict": "pass", "passed": 12, "total": 12},
                 "costUsd": 0.94, "durationSec": 610, "turns": 31, "asks": 1,
                 "diff": {"files": 5, "insertions": 180, "deletions": 30},
                 "branch": "captain/t_2-try-2"},
                {"variant": 3, "model": "haiku", "effort": null, "run": "r_53",
                 "outcome": "over_budget", "verify": null, "costUsd": 0.87,
                 "durationSec": 45, "turns": 9, "asks": 0, "diff": null, "branch": null}
            ],
            "pickedVariant": null, "pickReason": null
        })
    }

    fn cx<'a>(d: &'a Data, sel: &'static str) -> Cx<'a> {
        Cx {
            data: d,
            root: "t_1",
            sel,
        }
    }

    /// Loads presets and one finished trial for `t_2`, as the daemon would answer.
    fn loaded(v: &mut TrialTab, c: &Cx<'_>) {
        v.reply("presets", Ok(presets()), c);
        let e = v.reply(
            "list:t_2",
            Ok(
                json!({"items": [{"id": "tr_0193aaaa00007000800000000000beef",
                                  "state": "done"}]}),
            ),
            c,
        );
        let Effect::Fetch { tag, method, .. } = e else {
            panic!("show")
        };
        assert_eq!(method, "trial.show");
        v.reply(&tag, Ok(shown()), c);
    }

    #[test]
    fn a_leaf_with_no_trial_offers_eval_and_a_parent_refuses() {
        let d = data();
        let mut v = TrialTab::default();
        let leaf = cx(&d, "t_2");
        let Effect::Many(fetches) = v.changed(&leaf) else {
            panic!("fetches")
        };
        let methods: Vec<_> = fetches
            .iter()
            .filter_map(|e| match e {
                Effect::Fetch { method, .. } => Some(*method),
                _ => None,
            })
            .collect();
        assert_eq!(methods, ["trial.presets", "trial.list"]);
        v.reply("presets", Ok(presets()), &leaf);
        v.reply("list:t_2", Ok(json!({"items": []})), &leaf);
        let s = screen(70, 12, |f| v.draw(f, f.area(), &leaf));
        assert!(s.contains("还没跑过试验"), "{s}");
        assert!(s.contains("e 用「quick」跑"), "{s}");

        let parent = cx(&d, "t_1");
        let s = screen(70, 12, |f| v.draw(f, f.area(), &parent));
        assert!(s.contains("有子任务的任务不做执行对比"), "{s}");
        assert!(matches!(
            v.key(&key('e'), &parent),
            Effect::Notice(Notice { error: true, .. })
        ));
    }

    #[test]
    fn eval_shows_the_estimate_first_then_starts() {
        let d = data();
        let ctx = cx(&d, "t_2");
        let mut v = TrialTab::default();
        v.reply("presets", Ok(presets()), &ctx);
        let Effect::Preview {
            tag,
            method,
            params,
        } = v.key(&key('e'), &ctx)
        else {
            panic!("estimate")
        };
        assert_eq!((tag.as_str(), method), ("estimate", "trial.start"));
        assert_eq!(params, json!({"taskId": "t_2", "preset": "quick"}));
        // Nothing starts before the estimate is in.
        assert_eq!(v.key(&code(KeyCode::Enter), &ctx), Effect::None);
        v.reply(
            "estimate",
            Ok(json!({"trial": null, "ask": null, "estimate":
                {"perVariantUsd": [1.2, 1.2, 1.2], "totalUsd": 3.6, "samples": 7, "basis": "history"}})),
            &ctx,
        );
        let s = screen(80, 16, |f| v.draw(f, f.area(), &ctx));
        assert!(s.contains("预设 quick"), "{s}");
        assert!(s.contains("预估  ~$3.60"), "{s}");
        assert!(s.contains("按历史 7 次"), "{s}");
        assert!(s.contains("还剩 $26.00"), "{s}");
        assert!(s.contains("⏎ 开始"), "{s}");
        let Effect::Call {
            method,
            params,
            then,
            ..
        } = v.key(&code(KeyCode::Enter), &ctx)
        else {
            panic!("start")
        };
        assert_eq!(method, "trial.start");
        assert_eq!(params, json!({"taskId": "t_2", "preset": "quick"}));
        assert_eq!(then.as_deref(), Some("started"));
    }

    #[test]
    fn over_budget_or_over_today_is_refused_before_the_daemon() {
        let d = data();
        let ctx = cx(&d, "t_2");
        let mut v = TrialTab::default();
        let mut p = presets();
        p["remainingUsd"] = json!(1.5);
        v.reply("presets", Ok(p), &ctx);
        v.key(&key('e'), &ctx);
        v.reply(
            "estimate",
            Ok(
                json!({"estimate": {"perVariantUsd": [null, null, null], "totalUsd": null, "samples": 0,
                                   "basis": "none"}}),
            ),
            &ctx,
        );
        let s = screen(80, 16, |f| v.draw(f, f.area(), &ctx));
        assert!(s.contains("只剩 $1.50，这次要 $5.00，不跑"), "{s}");
        assert!(s.contains("没有历史数据，估不了"), "{s}");
        assert!(!s.contains("⏎ 开始"), "{s}");
        assert_eq!(v.key(&code(KeyCode::Enter), &ctx), Effect::None);
        v.key(&code(KeyCode::Esc), &ctx);

        // The estimate itself over the preset's budget.
        v.reply("presets", Ok(presets()), &ctx);
        v.key(&key('e'), &ctx);
        v.reply(
            "estimate",
            Ok(
                json!({"estimate": {"perVariantUsd": [2.5, 2.5, 2.5], "totalUsd": 7.5, "samples": 3,
                                   "basis": "history"}}),
            ),
            &ctx,
        );
        let s = screen(80, 16, |f| v.draw(f, f.area(), &ctx));
        assert!(s.contains("超过预算 $5.00"), "{s}");

        // The daemon's daily cap (§21.4, exit 7) says what is left.
        v.key(&code(KeyCode::Esc), &ctx);
        v.key(&key('e'), &ctx);
        let mut err = CaptainError::new(ErrorCode::Validation, "daily trial budget spent");
        err.body.data = Some(json!({"reason": "daily_budget", "remainingUsd": 0.2}));
        v.reply("estimate", Err(err), &ctx);
        let s = screen(80, 16, |f| v.draw(f, f.area(), &ctx));
        assert!(s.contains("24 小时内的实验额度用完了（还剩 $0.20）"), "{s}");
    }

    #[test]
    fn other_preset_and_custom_variants() {
        let d = data();
        let ctx = cx(&d, "t_2");
        let mut v = TrialTab::default();
        v.reply("presets", Ok(presets()), &ctx);
        v.key(&key('p'), &ctx);
        let s = screen(80, 12, |f| v.draw(f, f.area(), &ctx));
        assert!(s.contains("quick（默认）"), "{s}");
        assert!(s.contains("cheap  sonnet:medium haiku:high  $2.00"), "{s}");
        // The default first, then the others, then custom.
        v.key(&key('j'), &ctx);
        let Effect::Preview { params, .. } = v.key(&code(KeyCode::Enter), &ctx) else {
            panic!("cheap")
        };
        assert_eq!(params["preset"], json!("cheap"));
        v.key(&code(KeyCode::Esc), &ctx);

        let Effect::Prompt { tag, initial, .. } = v.key(&key('E'), &ctx) else {
            panic!("variants")
        };
        assert_eq!(initial, "opus:high,sonnet:high,sonnet:medium");
        assert!(matches!(
            v.prompted(&tag, "a,b,c,d,e".into(), &ctx),
            Effect::Notice(Notice { error: true, .. })
        ));
        v.key(&key('E'), &ctx);
        let Effect::Prompt { tag, initial, .. } =
            v.prompted("variants", "opus:high, sonnet:medium".into(), &ctx)
        else {
            panic!("verifier")
        };
        assert_eq!((tag.as_str(), initial.as_str()), ("verifier", "sonnet"));
        let Effect::Prompt { tag, initial, .. } = v.prompted("verifier", "haiku".into(), &ctx)
        else {
            panic!("budget")
        };
        assert_eq!((tag.as_str(), initial.as_str()), ("budget", "5"));
        let Effect::Preview { params, .. } = v.prompted("budget", "$3".into(), &ctx) else {
            panic!("estimate")
        };
        assert_eq!(
            params,
            json!({"taskId": "t_2", "variants": ["opus:high", "sonnet:medium"],
                   "verifier": "haiku", "budgetUsd": 3.0})
        );
    }

    #[test]
    fn variants_side_by_side_pick_with_a_reason_and_diff_two() {
        let d = data();
        let ctx = cx(&d, "t_2");
        let mut v = TrialTab::default();
        loaded(&mut v, &ctx);
        let s = screen(90, 20, |f| v.draw(f, f.area(), &ctx));
        assert!(s.contains("tr_0000beef · 跑完了，待选"), "{s}");
        assert!(s.contains("花了 $4.12 / 预算 $6.00"), "{s}");
        assert!(s.contains("opus:high"), "{s}");
        assert!(s.contains("通过 12/12"), "{s}");
        assert!(s.contains("$0.94"), "{s}");
        assert!(s.contains("14m"), "{s}");
        assert!(s.contains("6f +210 −34"), "{s}");
        assert!(s.contains("超预算"), "{s}");
        assert!(s.contains("分支  captain/t_2-try-1"), "{s}");

        // ⏎: variant 1 against its base.
        let Effect::Fetch {
            method,
            params,
            tag,
        } = v.key(&code(KeyCode::Enter), &ctx)
        else {
            panic!("diff")
        };
        assert_eq!(method, "trial.diff");
        assert_eq!(
            params,
            json!({"trialId": "tr_0193aaaa00007000800000000000beef", "a": 1})
        );
        let Effect::Overlay { title, diff, .. } = v.reply(
            &tag,
            Ok(json!({"patch": "+x\n-y", "truncated": false})),
            &ctx,
        ) else {
            panic!("overlay")
        };
        assert_eq!((title.as_str(), diff), ("diff #1", true));

        // v on 1, v on 2: the two against each other.
        v.key(&key('v'), &ctx);
        v.key(&key('j'), &ctx);
        let Effect::Fetch { params, .. } = v.key(&key('v'), &ctx) else {
            panic!("diff two")
        };
        assert_eq!(params["a"], json!(1));
        assert_eq!(params["b"], json!(2));

        // Variant 2 is the cheapest that passed: the reason is offered.
        let s = screen(90, 20, |f| v.draw(f, f.area(), &ctx));
        assert!(s.contains("验收全过里最便宜的"), "{s}");
        let Effect::Prompt { tag, initial, .. } = v.key(&key('*'), &ctx) else {
            panic!("reason")
        };
        assert_eq!(initial, "验收全过里最便宜的");
        assert!(matches!(
            v.prompted(&tag, "  ".into(), &ctx),
            Effect::Notice(Notice { error: true, .. })
        ));
        let Effect::Call {
            method,
            params,
            confirmed,
            ..
        } = v.prompted(&tag, "测试全过、成本最低".into(), &ctx)
        else {
            panic!("pick")
        };
        assert_eq!(method, "trial.pick");
        assert!(confirmed);
        assert_eq!(
            params,
            json!({"trialId": "tr_0193aaaa00007000800000000000beef", "variant": 2,
                   "reason": "测试全过、成本最低"})
        );
    }

    #[test]
    fn a_running_trial_stops_on_the_second_s_and_cannot_be_picked() {
        let d = data();
        let ctx = cx(&d, "t_2");
        let mut v = TrialTab::default();
        loaded(&mut v, &ctx);
        let mut t = shown();
        t["state"] = json!("running");
        v.reply("show:x", Ok(t), &ctx);
        assert!(matches!(
            v.key(&key('*'), &ctx),
            Effect::Notice(Notice { error: true, .. })
        ));
        assert!(matches!(
            v.key(&key('s'), &ctx),
            Effect::Notice(Notice { error: true, .. })
        ));
        let Effect::Call { method, .. } = v.key(&key('s'), &ctx) else {
            panic!("stop")
        };
        assert_eq!(method, "trial.stop");
        // Any other key in between disarms it.
        v.key(&key('s'), &ctx);
        v.key(&key('j'), &ctx);
        assert!(matches!(v.key(&key('s'), &ctx), Effect::Notice(_)));
    }

    #[test]
    fn a_picked_trial_shows_why() {
        let d = data();
        let ctx = cx(&d, "t_2");
        let mut v = TrialTab::default();
        loaded(&mut v, &ctx);
        let mut t = shown();
        t["state"] = json!("picked");
        t["pickedVariant"] = json!(2);
        t["pickReason"] = json!("测试全过、成本最低");
        v.reply("show:x", Ok(t), &ctx);
        let s = screen(90, 20, |f| v.draw(f, f.area(), &ctx));
        assert!(s.contains("★ 选了 #2：测试全过、成本最低"), "{s}");
        assert!(s.contains("已选"), "{s}");
    }

    #[test]
    fn a_diff_without_a_whole_patch_is_read_file_by_file() {
        let d = data();
        let ctx = cx(&d, "t_2");
        let mut v = TrialTab::default();
        loaded(&mut v, &ctx);
        let Effect::Fetch { tag, .. } = v.key(&code(KeyCode::Enter), &ctx) else {
            panic!("diff")
        };
        let files = json!({"patch": null, "truncated": false, "files": [
            {"path": "work.txt", "status": "added", "additions": 1, "deletions": 0},
            {"path": "guard.txt", "status": "added", "additions": 2, "deletions": 0}]});
        let Effect::Many(reads) = v.reply(&tag, Ok(files), &ctx) else {
            panic!("reads")
        };
        let paths: Vec<Value> = reads
            .iter()
            .filter_map(|e| match e {
                Effect::Fetch { params, .. } => Some(params["path"].clone()),
                _ => None,
            })
            .collect();
        assert_eq!(paths, [json!("work.txt"), json!("guard.txt")]);
        // Answers come in any order; the overlay waits for both, in file order.
        assert_eq!(
            v.reply("part:1", Ok(json!({"patch": "+guard"})), &ctx),
            Effect::None
        );
        let Effect::Overlay { title, lines, .. } =
            v.reply("part:0", Ok(json!({"patch": "+hello"})), &ctx)
        else {
            panic!("overlay")
        };
        assert_eq!(title, "diff #1");
        assert_eq!(
            lines,
            [
                "work.txt  +1 −0",
                "guard.txt  +2 −0",
                "",
                "+hello",
                "+guard"
            ]
        );
    }

    #[test]
    fn short_ids_and_durations() {
        assert_eq!(short("tr_0193aaaa00007000800000000000beef"), "tr_0000beef");
        assert_eq!(duration(Some(45.0)), "45s");
        assert_eq!(duration(Some(840.0)), "14m");
        assert_eq!(duration(Some(3900.0)), "1h05");
        assert_eq!(duration(None), "—");
        assert_eq!(
            split_variants("opus:high，sonnet:medium  haiku"),
            ["opus:high", "sonnet:medium", "haiku"]
        );
    }
}
