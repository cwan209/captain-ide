//! The human form of `task.report`: where a task's time, tokens and money went, its subtree
//! included. One pure renderer, two outputs: `capi task report` prints it (ANSI colour only on a
//! terminal) and the task page's 报告 tab draws the same lines with ratatui styles.
//!
//! Without colour every kind still reads apart: the stacked bar uses a different glyph per kind.

use serde::Deserialize;
use serde_json::Value;
use unicode_width::UnicodeWidthStr;

#[derive(Debug, Clone, Copy, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Tokens {
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
}

impl Tokens {
    /// Everything the model read: fresh input and both kinds of cache.
    #[must_use]
    pub fn read(&self) -> u64 {
        self.input + self.cache_read + self.cache_write
    }
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Totals {
    pub wall_ms: u64,
    pub llm_ms: u64,
    pub tool_ms: u64,
    pub subagent_ms: u64,
    pub wait_person_ms: u64,
    pub idle_ms: u64,
    pub captain_ms: u64,
    pub tokens: Tokens,
    pub cost_usd: f64,
    pub cost_is_estimate: bool,
    pub runs: u64,
    pub llm_calls: u64,
    pub tool_calls: u64,
}

impl Totals {
    /// Milliseconds by kind, in [`Kind::ALL`] order.
    #[must_use]
    pub fn by_kind(&self) -> [u64; 6] {
        [
            self.llm_ms,
            self.tool_ms,
            self.subagent_ms,
            self.wait_person_ms,
            self.captain_ms,
            self.idle_ms,
        ]
    }

    #[must_use]
    pub fn agent_ms(&self) -> u64 {
        self.by_kind().iter().sum()
    }
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Segment {
    pub kind: String,
    pub start: String,
    pub end: String,
    pub ms: u64,
    pub label: String,
    pub tool: Option<String>,
    pub model: Option<String>,
    pub tokens: Option<Tokens>,
    pub cost_usd: Option<f64>,
    pub ok: Option<bool>,
    pub merged: Option<u64>,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Run {
    pub run_id: String,
    pub task_id: Option<String>,
    pub role: String,
    pub model: String,
    pub state: String,
    pub created_at: String,
    pub started_at: Option<String>,
    pub ended_at: Option<String>,
    pub source: String,
    pub totals: Totals,
    pub segments: Vec<Segment>,
    pub segments_merged: u64,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Task {
    pub id: String,
    pub parent_id: Option<String>,
    pub depth: usize,
    pub title: String,
    pub intent: String,
    pub start: Option<String>,
    pub end: Option<String>,
    pub own: Totals,
    pub subtree: Totals,
    pub run_ids: Vec<String>,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Hint {
    pub rule: String,
    pub severity: String,
    pub message: String,
    pub task_id: Option<String>,
    pub run_id: Option<String>,
    pub saving_ms: Option<u64>,
    pub saving_usd: Option<f64>,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Report {
    pub root_id: String,
    pub generated_at: String,
    pub tasks: Vec<Task>,
    pub runs: Vec<Run>,
    pub hints: Vec<Hint>,
}

impl Report {
    /// # Errors
    /// When the value is not a report.
    pub fn parse(v: &Value) -> Result<Self, String> {
        Self::deserialize(v).map_err(|e| e.to_string())
    }
}

/// What a stretch of time was spent on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Llm,
    Tool,
    Subagent,
    WaitPerson,
    Captain,
    Idle,
}

impl Kind {
    /// The order of the bar and the legend, which is also [`Totals::by_kind`]'s.
    pub const ALL: [Self; 6] = [
        Self::Llm,
        Self::Tool,
        Self::Subagent,
        Self::WaitPerson,
        Self::Captain,
        Self::Idle,
    ];

    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "llm" => Self::Llm,
            "tool" => Self::Tool,
            "subagent" => Self::Subagent,
            "wait_person" => Self::WaitPerson,
            "captain" => Self::Captain,
            "idle" => Self::Idle,
            _ => return None,
        })
    }

    /// Every icon is two cells wide in every terminal, so the columns after it line up.
    #[must_use]
    pub fn icon(self) -> &'static str {
        match self {
            Self::Llm => "🧠",
            Self::Tool => "🔧",
            Self::Subagent => "🤖",
            Self::WaitPerson => "✋",
            Self::Captain => "🧭",
            Self::Idle => "💤",
        }
    }

    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Llm => "LLM",
            Self::Tool => "脚本·工具",
            Self::Subagent => "子 agent",
            Self::WaitPerson => "等人",
            Self::Captain => "Captain",
            Self::Idle => "空闲",
        }
    }

    /// The bar's glyph when there is no colour to tell kinds apart.
    #[must_use]
    pub fn glyph(self) -> char {
        match self {
            Self::Llm => '█',
            Self::Tool => '▓',
            Self::Subagent => '▒',
            Self::WaitPerson => '░',
            Self::Captain => '▪',
            Self::Idle => '·',
        }
    }

    #[must_use]
    pub fn tone(self) -> Tone {
        match self {
            Self::Llm => Tone::Llm,
            Self::Tool => Tone::Tool,
            Self::Subagent => Tone::Subagent,
            Self::WaitPerson => Tone::Wait,
            Self::Captain => Tone::Captain,
            Self::Idle => Tone::Idle,
        }
    }
}

/// How a piece of text is meant to look; each output maps it to its own styles.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Plain,
    Head,
    Dim,
    Llm,
    Tool,
    Subagent,
    Wait,
    Captain,
    Idle,
    Warn,
    Bad,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Piece {
    pub text: String,
    pub tone: Tone,
}

pub type RLine = Vec<Piece>;

fn p(text: impl Into<String>, tone: Tone) -> Piece {
    Piece {
        text: text.into(),
        tone,
    }
}

/// `1h02m`, `3m05s`, `12s`, `0.4s`.
#[must_use]
pub fn dur(ms: u64) -> String {
    let s = ms / 1000;
    if ms < 1000 {
        format!("{}.{}s", ms / 1000, ms / 100)
    } else if s < 60 {
        format!("{s}s")
    } else if s < 3600 {
        format!("{}m{:02}s", s / 60, s % 60)
    } else {
        format!("{}h{:02}m", s / 3600, (s % 3600) / 60)
    }
}

/// `850`, `12.3k`, `123k`, `1.2M`.
#[must_use]
pub fn count(n: u64) -> String {
    #[allow(clippy::cast_precision_loss)]
    let f = n as f64;
    if n < 1000 {
        n.to_string()
    } else if n < 100_000 {
        format!("{:.1}k", f / 1000.0)
    } else if n < 1_000_000 {
        format!("{:.0}k", f / 1000.0)
    } else {
        format!("{:.1}M", f / 1_000_000.0)
    }
}

/// `$0.42`, `<$0.01`; `~` when it is an estimate.
#[must_use]
pub fn money(usd: f64, estimate: bool) -> String {
    let t = if usd <= 0.0 {
        "$0".to_owned()
    } else if usd < 0.005 {
        "<$0.01".to_owned()
    } else {
        format!("${usd:.2}")
    };
    if estimate && usd > 0.0 {
        format!("~{t}")
    } else {
        t
    }
}

/// Read / written tokens, as one short figure.
fn tok(t: &Tokens) -> String {
    if t.read() == 0 && t.output == 0 {
        return String::new();
    }
    format!("{}→{}", count(t.read()), count(t.output))
}

fn pct(part: u64, whole: u64) -> u64 {
    (part * 100 + whole / 2).checked_div(whole).unwrap_or(0)
}

/// Milliseconds since the epoch for `2026-12-19T07:39:27.123Z` (the protocol's only form).
#[must_use]
pub fn epoch_ms(ts: &str) -> Option<i64> {
    if ts.len() < 20 || !ts.ends_with('Z') {
        return None;
    }
    let num = |r: std::ops::Range<usize>| -> Option<i64> { ts.get(r)?.parse().ok() };
    let (year, month, day) = (num(0..4)?, num(5..7)?, num(8..10)?);
    let (hour, min, sec) = (num(11..13)?, num(14..16)?, num(17..19)?);
    let frac = ts.get(19..ts.len() - 1).unwrap_or("");
    let ms = match frac.strip_prefix('.') {
        Some(f) if !f.is_empty() => {
            let digits: String = f.chars().chain("000".chars()).take(3).collect();
            digits.parse::<i64>().ok()?
        }
        _ => 0,
    };
    // Days from civil (Howard Hinnant).
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let yoe = year - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(((days * 24 + hour) * 60 + min) * 60_000 + sec * 1000 + ms)
}

/// `+mm:ss` (or `+h:mm:ss`) of `ts` after `base`.
fn rel(ts: &str, base: Option<i64>) -> String {
    let (Some(t), Some(b)) = (epoch_ms(ts), base) else {
        return String::new();
    };
    let s = (t - b).max(0) / 1000;
    if s >= 3600 {
        format!("+{}:{:02}:{:02}", s / 3600, (s % 3600) / 60, s % 60)
    } else {
        format!("+{:02}:{:02}", s / 60, s % 60)
    }
}

fn cut(s: &str, w: usize) -> String {
    crate::panel::sidebar::fit(s, w)
}

/// `s` padded on the left to `w` cells.
fn right(s: &str, w: usize) -> String {
    format!("{}{s}", " ".repeat(w.saturating_sub(s.width())))
}

/// `s` padded on the right to `w` cells.
fn left(s: &str, w: usize) -> String {
    format!("{s}{}", " ".repeat(w.saturating_sub(s.width())))
}

/// Splits `width` cells between `parts` in proportion (largest remainder), a part that is not
/// zero getting at least one cell when there is room.
fn shares(parts: &[u64], width: usize) -> Vec<usize> {
    let total: u64 = parts.iter().sum();
    if total == 0 || width == 0 {
        return vec![0; parts.len()];
    }
    let w = width as u64;
    let mut cells: Vec<usize> = parts
        .iter()
        .map(|&x| usize::try_from(x * w / total).unwrap_or(0))
        .collect();
    let mut rest: Vec<(u64, usize)> = parts
        .iter()
        .enumerate()
        .map(|(i, &x)| (x * w % total, i))
        .collect();
    rest.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    let mut left_over = width.saturating_sub(cells.iter().sum());
    for (_, i) in &rest {
        if left_over == 0 {
            break;
        }
        cells[*i] += 1;
        left_over -= 1;
    }
    // A sliver stays visible: take a cell from the widest part.
    for i in 0..parts.len() {
        if parts[i] > 0 && cells[i] == 0 {
            let (wi, wc) = cells
                .iter()
                .enumerate()
                .max_by_key(|(_, c)| **c)
                .map_or((0, 0), |(i, c)| (i, *c));
            if wc > 1 {
                cells[wi] -= 1;
                cells[i] = 1;
            }
        }
    }
    cells
}

/// A bar `cells` wide for `ms` out of `max`, in eighths.
fn mini_bar(ms: u64, max: u64, cells: usize) -> String {
    const EIGHTHS: [char; 8] = ['▏', '▎', '▍', '▌', '▋', '▊', '▉', '█'];
    if max == 0 || cells == 0 {
        return String::new();
    }
    let eighths = (ms * cells as u64 * 8).div_ceil(max).max(u64::from(ms > 0));
    let full = usize::try_from(eighths / 8).unwrap_or(0).min(cells);
    let mut s = "█".repeat(full);
    let part = usize::try_from(eighths % 8).unwrap_or(0);
    if part > 0 && full < cells {
        s.push(EIGHTHS[part - 1]);
    }
    s
}

/// The report as lines no wider than `cols` cells. `color` says the output can show colour: then
/// the bar is solid and colour tells kinds apart, otherwise each kind has its own glyph.
#[must_use]
pub fn render(r: &Report, cols: usize, color: bool) -> Vec<RLine> {
    let cols = cols.max(40);
    let mut out: Vec<RLine> = Vec::new();
    let Some(root) = r.tasks.first() else {
        out.push(vec![p("这个任务还没有报告", Tone::Dim)]);
        return out;
    };
    if r.runs.is_empty() {
        out.push(vec![
            p("📊 ", Tone::Plain),
            p(cut(&root.title, cols.saturating_sub(3)), Tone::Head),
        ]);
        out.push(vec![p(
            "还没开始执行：开始执行后，这里出现每个任务的时间线、LLM/工具/等待占比和花费。",
            Tone::Dim,
        )]);
        out.push(Vec::new());
        tree(&mut out, r, cols);
        return out;
    }
    header(&mut out, r, root, cols, color);
    out.push(Vec::new());
    tree(&mut out, r, cols);
    out.push(Vec::new());
    runs(&mut out, r, cols);
    hints(&mut out, r, cols);
    out
}

fn header(out: &mut Vec<RLine>, r: &Report, root: &Task, cols: usize, color: bool) {
    let t = &root.subtree;
    out.push(vec![
        p("📊 ", Tone::Plain),
        p(cut(&root.title, cols.saturating_sub(3)), Tone::Head),
    ]);
    let agent = t.agent_ms();
    let mut facts = vec![
        format!("墙钟 {}", dur(t.wall_ms)),
        format!("agent 时间 {}", dur(agent)),
        format!("{} 次运行", t.runs),
        format!("{} 次 LLM", t.llm_calls),
        format!("{} 次工具", t.tool_calls),
    ];
    if r.tasks.len() > 1 {
        facts.push(format!("{} 个任务", r.tasks.len()));
    }
    wrap_words(out, &facts, " · ", cols, Tone::Plain);
    if agent > t.wall_ms && t.wall_ms > 0 {
        out.push(vec![p(
            cut(
                "（运行有重叠：并行子任务或等验收，agent 时间比墙钟长）",
                cols,
            ),
            Tone::Dim,
        )]);
    }
    let parts = t.by_kind();
    if agent == 0 {
        out.push(vec![p("还没有运行记录", Tone::Dim)]);
    } else {
        let cells = shares(&parts, cols.min(72));
        let mut bar = Vec::new();
        for (k, n) in Kind::ALL.iter().zip(&cells) {
            if *n > 0 {
                let g = if color { '█' } else { k.glyph() };
                bar.push(p(g.to_string().repeat(*n), k.tone()));
            }
        }
        out.push(bar);
        let mut legend: Vec<RLine> = Vec::new();
        for (k, ms) in Kind::ALL.iter().zip(parts) {
            if ms > 0 {
                let g = if color { '█' } else { k.glyph() };
                legend.push(vec![
                    p(g.to_string(), k.tone()),
                    p(
                        format!(" {} {}% {}", k.name(), pct(ms, agent), dur(ms)),
                        Tone::Plain,
                    ),
                ]);
            }
        }
        wrap_pieces(out, legend, "  ", cols);
    }
    let tk = &t.tokens;
    let facts = vec![
        format!("token 输入 {}", count(tk.input)),
        format!("输出 {}", count(tk.output)),
        format!("缓存读 {}", count(tk.cache_read)),
        format!("缓存写 {}", count(tk.cache_write)),
        format!("花费 {}", money(t.cost_usd, t.cost_is_estimate)),
    ];
    wrap_words(out, &facts, " · ", cols, Tone::Plain);
    if t.cost_is_estimate {
        out.push(vec![p(
            cut(
                "~$ 是估算：交互式会话只报估算花费，验收这类无头运行才有账单精确值",
                cols,
            ),
            Tone::Dim,
        )]);
    }
}

/// Lays `words` out joined by `sep`, starting a new line before one that would not fit.
fn wrap_words(out: &mut Vec<RLine>, words: &[String], sep: &str, cols: usize, tone: Tone) {
    let lines = words
        .iter()
        .map(|w| vec![p(cut(w, cols), tone)])
        .collect::<Vec<_>>();
    wrap_pieces(out, lines, sep, cols);
}

fn wrap_pieces(out: &mut Vec<RLine>, items: Vec<RLine>, sep: &str, cols: usize) {
    let mut line: RLine = Vec::new();
    let mut used = 0;
    for item in items {
        let w: usize = item.iter().map(|x| x.text.width()).sum();
        if used > 0 && used + sep.width() + w > cols {
            out.push(std::mem::take(&mut line));
            used = 0;
        }
        if used > 0 {
            line.push(p(sep, Tone::Dim));
            used += sep.width();
        }
        used += w;
        line.extend(item);
    }
    if !line.is_empty() {
        out.push(line);
    }
}

/// Right-hand columns of the task table and of segment rows.
const TIME_W: usize = 7;
const PCT_W: usize = 5;
const TOK_W: usize = 12;
const COST_W: usize = 7;

/// Below this many columns the token and LLM-share columns are left out.
const WIDE: usize = 72;

fn tree(out: &mut Vec<RLine>, r: &Report, cols: usize) {
    let wide = cols >= WIDE;
    let right_w = if wide {
        TIME_W + PCT_W + TOK_W + COST_W + 4
    } else {
        TIME_W + COST_W + 2
    };
    let title_w = cols.saturating_sub(right_w).max(10);
    let head = if wide {
        format!(
            " {} {} {} {}",
            right("时间", TIME_W),
            right("LLM", PCT_W),
            right("读→写 token", TOK_W),
            right("花费", COST_W),
        )
    } else {
        format!(" {} {}", right("时间", TIME_W), right("花费", COST_W))
    };
    out.push(vec![p(
        format!("{}{head}", left(&cut("任务（含子任务）", title_w), title_w)),
        Tone::Dim,
    )]);
    let base = r.tasks.first().map_or(0, |t| t.depth);
    for t in &r.tasks {
        let s = &t.subtree;
        let indent = "  ".repeat(t.depth.saturating_sub(base));
        let mark = if t.depth > base { "└ " } else { "" };
        let title = cut(&format!("{indent}{mark}{}", t.title), title_w);
        let agent = s.agent_ms();
        let cost = right(&money(s.cost_usd, s.cost_is_estimate), COST_W);
        let cells = if wide {
            format!(
                " {} {} {} {cost}",
                right(&dur(agent), TIME_W),
                right(&format!("{}%", pct(s.llm_ms, agent)), PCT_W),
                right(&tok(&s.tokens), TOK_W),
            )
        } else {
            format!(" {} {cost}", right(&dur(agent), TIME_W))
        };
        out.push(vec![
            p(left(&title, title_w), Tone::Plain),
            p(cells, Tone::Dim),
        ]);
    }
}

fn runs(out: &mut Vec<RLine>, r: &Report, cols: usize) {
    let mut placed = std::collections::HashSet::new();
    for t in &r.tasks {
        let mine: Vec<&Run> = r
            .runs
            .iter()
            .filter(|x| x.task_id.as_deref() == Some(t.id.as_str()))
            .collect();
        if mine.is_empty() {
            continue;
        }
        out.push(vec![p(cut(&format!("── {}", t.title), cols), Tone::Head)]);
        for x in mine {
            placed.insert(x.run_id.as_str());
            run(out, x, cols);
        }
    }
    let rest: Vec<&Run> = r
        .runs
        .iter()
        .filter(|x| !placed.contains(x.run_id.as_str()))
        .collect();
    if !rest.is_empty() {
        out.push(vec![p("── 其他运行", Tone::Head)]);
        for x in rest {
            run(out, x, cols);
        }
    }
}

fn run(out: &mut Vec<RLine>, x: &Run, cols: usize) {
    const BAR_W: usize = 8;
    let t = &x.totals;
    let mut facts = vec![
        x.role.clone(),
        x.model.clone(),
        state_name(&x.state).to_owned(),
        dur(t.agent_ms()),
    ];
    let tk = tok(&t.tokens);
    if !tk.is_empty() {
        facts.push(tk);
    }
    facts.push(money(t.cost_usd, t.cost_is_estimate));
    if x.source == "events" {
        facts.push("只有 Captain 的记录".into());
    }
    let id = short(&x.run_id);
    let room = cols.saturating_sub(2 + id.width());
    out.push(vec![
        p("▶ ", Tone::Plain),
        p(id, Tone::Head),
        p(cut(&format!(" {}", facts.join(" · ")), room), Tone::Dim),
    ]);
    // From the run's creation: Captain's queueing before the start is part of the run.
    let base = epoch_ms(&x.created_at);
    let max = x.segments.iter().map(|s| s.ms).max().unwrap_or(0);
    let wide = cols >= WIDE;
    // Indent and icon, +mm:ss, duration, bar, (tokens, cost,) label.
    let fixed = 5 + 8 + 1 + TIME_W + 1 + BAR_W + if wide { TOK_W + COST_W + 3 } else { 1 };
    let label_w = cols.saturating_sub(fixed).max(8);
    for s in &x.segments {
        let kind = Kind::parse(&s.kind);
        let (icon, tone) = kind.map_or(("❔", Tone::Plain), |k| (k.icon(), k.tone()));
        let mut label = local_label(&s.label);
        if let Some(tool) = &s.tool
            && !label.starts_with(tool.as_str())
        {
            label = format!("{tool} {label}");
        }
        if let Some(n) = s.merged {
            label = format!("{label} ×{n}");
        }
        let failed = s.ok == Some(false);
        if failed {
            label = format!("✗ {label}");
        }
        let at = rel(&s.start, base);
        let at = if at.len() > 8 { at } else { left(&at, 8) };
        out.push(vec![
            p(format!("  {icon} "), Tone::Plain),
            p(at, Tone::Dim),
            p(format!(" {}", right(&dur(s.ms), TIME_W)), Tone::Plain),
            p(
                format!(" {}", left(&mini_bar(s.ms, max, BAR_W), BAR_W)),
                tone,
            ),
            p(
                if wide {
                    format!(
                        " {} {}",
                        right(&s.tokens.as_ref().map(tok).unwrap_or_default(), TOK_W),
                        right(
                            &s.cost_usd.map(|c| money(c, false)).unwrap_or_default(),
                            COST_W
                        ),
                    )
                } else {
                    String::new()
                },
                Tone::Dim,
            ),
            p(
                format!(" {}", cut(&label, label_w)),
                if failed { Tone::Bad } else { Tone::Plain },
            ),
        ]);
    }
    if x.segments.is_empty() {
        out.push(vec![p("  （没有分段记录）", Tone::Dim)]);
    }
    if x.segments_merged > 0 {
        out.push(vec![p(
            cut(
                &format!("  …另有 {} 个短片段并进了相邻的段", x.segments_merged),
                cols,
            ),
            Tone::Dim,
        )]);
    }
}

/// The session-log parser labels in English; the few fixed forms read better in the UI's words.
fn local_label(label: &str) -> String {
    if label == "waiting for input" {
        return "等输入".into();
    }
    if label == "waiting for subtasks" {
        return "等子任务".into();
    }
    if let Some(text) = label.strip_prefix("reply: ") {
        return format!("回复：{text}");
    }
    if let Some(why) = label.strip_prefix("API error: ") {
        return format!("API 出错：{why}");
    }
    if let Some(tools) = label.strip_prefix("→ ") {
        return format!("调用 {tools}");
    }
    label.to_owned()
}

fn state_name(s: &str) -> &str {
    match s {
        "queued" => "排队中",
        "starting" => "启动中",
        "working" => "工作中",
        "idle" => "空闲",
        "waiting_permission" => "等授权",
        "errored" => "出错",
        "stuck" => "卡住",
        "exited" => "已结束",
        "killed" => "被停止",
        "interrupted" => "被中断",
        other => other,
    }
}

/// A run id as the rest of capi shows it: prefix and the last 8.
fn short(id: &str) -> String {
    match id.split_once('_') {
        Some((pre, rest)) if rest.len() > 8 => format!("{pre}_{}", &rest[rest.len() - 8..]),
        _ => id.to_owned(),
    }
}

fn hints(out: &mut Vec<RLine>, r: &Report, cols: usize) {
    out.push(Vec::new());
    if r.hints.is_empty() {
        out.push(vec![p("💡 没看出明显可以优化的地方", Tone::Dim)]);
        return;
    }
    out.push(vec![p("💡 可以优化的地方", Tone::Head)]);
    for h in &r.hints {
        let warn = h.severity == "warn";
        let mut saving = Vec::new();
        if let Some(ms) = h.saving_ms.filter(|m| *m > 0) {
            saving.push(dur(ms));
        }
        if let Some(usd) = h.saving_usd.filter(|u| *u > 0.0) {
            saving.push(money(usd, false));
        }
        let task = h
            .task_id
            .as_deref()
            .filter(|id| Some(*id) != r.tasks.first().map(|t| t.id.as_str()))
            .and_then(|id| r.tasks.iter().find(|t| t.id == id))
            .map(|t| format!("［{}］", t.title))
            .unwrap_or_default();
        let mut line = vec![
            p(
                if warn { "  ⚠ " } else { "  ℹ " },
                if warn { Tone::Warn } else { Tone::Dim },
            ),
            p(format!("{task}{}", h.message), Tone::Plain),
        ];
        if !saving.is_empty() {
            line.push(p(format!("（约可省 {}）", saving.join(" / ")), Tone::Warn));
        }
        wrap_line(out, line, cols, 4);
    }
}

/// Breaks one long line into several no wider than `cols`, continuation lines indented.
fn wrap_line(out: &mut Vec<RLine>, line: RLine, cols: usize, indent: usize) {
    let mut cur: RLine = Vec::new();
    let mut used = 0;
    for piece in line {
        let mut buf = String::new();
        for c in piece.text.chars() {
            let cw = unicode_width::UnicodeWidthChar::width(c).unwrap_or(0);
            if used + cw > cols {
                if !buf.is_empty() {
                    cur.push(p(std::mem::take(&mut buf), piece.tone));
                }
                out.push(std::mem::take(&mut cur));
                cur.push(p(" ".repeat(indent), Tone::Plain));
                used = indent;
            }
            buf.push(c);
            used += cw;
        }
        if !buf.is_empty() {
            cur.push(p(buf, piece.tone));
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
}

/// Plain text, trailing blanks trimmed.
#[must_use]
pub fn plain(lines: &[RLine]) -> String {
    lines
        .iter()
        .map(|l| {
            l.iter()
                .map(|x| x.text.as_str())
                .collect::<String>()
                .trim_end()
                .to_owned()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Text with ANSI colours, for a terminal.
#[must_use]
pub fn ansi(lines: &[RLine]) -> String {
    lines
        .iter()
        .map(|l| {
            let mut s = String::new();
            for x in l {
                let code = match x.tone {
                    Tone::Plain => "",
                    Tone::Head => "1",
                    Tone::Dim | Tone::Idle => "2",
                    Tone::Llm => "35",
                    Tone::Tool => "36",
                    Tone::Subagent => "34",
                    Tone::Wait | Tone::Warn => "33",
                    Tone::Captain => "32",
                    Tone::Bad => "31",
                };
                if code.is_empty() {
                    s.push_str(&x.text);
                } else {
                    s.push_str("\x1b[");
                    s.push_str(code);
                    s.push('m');
                    s.push_str(&x.text);
                    s.push_str("\x1b[0m");
                }
            }
            s.trim_end().to_owned()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
pub mod fixtures {
    //! Hand-built reports (the daemon side lands in parallel), shaped like the 1.19.0 schema.

    use serde_json::{Value, json};

    fn totals(llm: u64, tool: u64, sub: u64, wait: u64, idle: u64, cap: u64, cost: f64) -> Value {
        json!({
            "wallMs": llm + tool + sub + wait + idle + cap,
            "llmMs": llm, "toolMs": tool, "subagentMs": sub, "waitPersonMs": wait,
            "idleMs": idle, "captainMs": cap,
            "tokens": {"input": 1200, "output": 8400, "cacheRead": 1_250_000, "cacheWrite": 42_000},
            "costUsd": cost, "costIsEstimate": false, "runs": 1, "llmCalls": 14, "toolCalls": 23
        })
    }

    fn seg(kind: &str, start: &str, ms: u64, label: &str, tool: Option<&str>) -> Value {
        json!({
            "kind": kind, "start": start, "end": start, "ms": ms, "label": label, "tool": tool,
            "model": if kind == "llm" { Some("claude-opus-5-5") } else { None },
            "tokens": if kind == "llm" {
                Some(json!({"input": 300, "output": 2100, "cacheRead": 310_000, "cacheWrite": 9000}))
            } else { None },
            "costUsd": if kind == "llm" { Some(0.12) } else { None },
            "ok": if kind == "tool" { Some(label != "pnpm test") } else { None },
        })
    }

    #[must_use]
    pub fn report() -> Value {
        let mut parent = totals(600_000, 300_000, 60_000, 120_000, 30_000, 10_000, 1.84);
        parent["wallMs"] = json!(900_000);
        parent["runs"] = json!(3);
        json!({
            "rootId": "t_00000000000000000000000000000a01",
            "generatedAt": "2026-12-19T08:00:00.000Z",
            "tasks": [
                {"id": "t_00000000000000000000000000000a01", "parentId": null, "depth": 0, "title": "给首页加暗色模式",
                 "intent": "todo", "start": "2026-12-19T07:40:00.000Z", "end": null,
                 "own": totals(120_000, 20_000, 0, 120_000, 30_000, 5000, 0.40),
                 "subtree": parent, "runIds": ["r_000000000000000000000000aaaa1111"]},
                {"id": "t_00000000000000000000000000000a02", "parentId": "t_00000000000000000000000000000a01", "depth": 1, "title": "改 CSS 变量",
                 "intent": "todo", "start": null, "end": null,
                 "own": totals(300_000, 200_000, 60_000, 0, 0, 3000, 0.98),
                 "subtree": totals(300_000, 200_000, 60_000, 0, 0, 3000, 0.98),
                 "runIds": ["r_000000000000000000000000cccc2222"]},
                {"id": "t_00000000000000000000000000000a03", "parentId": "t_00000000000000000000000000000a01", "depth": 1, "title": "写测试",
                 "intent": "todo", "start": null, "end": null,
                 "own": totals(180_000, 80_000, 0, 0, 0, 2000, 0.46),
                 "subtree": totals(180_000, 80_000, 0, 0, 0, 2000, 0.46),
                 "runIds": []}
            ],
            "runs": [
                {"runId": "r_000000000000000000000000aaaa1111", "taskId": "t_00000000000000000000000000000a01", "role": "leader",
                 "model": "claude-opus-5-5", "state": "working",
                 "createdAt": "2026-12-19T07:40:00.000Z", "startedAt": "2026-12-19T07:40:02.000Z",
                 "endedAt": null, "source": "transcript",
                 "totals": totals(120_000, 20_000, 0, 120_000, 30_000, 5000, 0.40),
                 "segments": [
                    seg("captain", "2026-12-19T07:40:00.000Z", 2000, "排队、启动", None),
                    seg("llm", "2026-12-19T07:40:02.000Z", 45_000, "claude-opus-5-5", None),
                    seg("tool", "2026-12-19T07:40:47.000Z", 1200, "src/theme.css", Some("Read")),
                    seg("wait_person", "2026-12-19T07:41:00.000Z", 120_000, "问：用哪套配色？", None),
                    seg("idle", "2026-12-19T07:43:00.000Z", 30_000, "等子任务", None)
                 ],
                 "segmentsMerged": 4},
                {"runId": "r_000000000000000000000000cccc2222", "taskId": "t_00000000000000000000000000000a02", "role": "worker",
                 "model": "claude-sonnet-5-5", "state": "exited",
                 "createdAt": "2026-12-19T07:44:00.000Z", "startedAt": "2026-12-19T07:44:01.000Z",
                 "endedAt": "2026-12-19T07:53:00.000Z", "source": "events",
                 "totals": totals(300_000, 200_000, 60_000, 0, 0, 3000, 0.98),
                 "segments": [
                    seg("tool", "2026-12-19T07:45:00.000Z", 95_000, "pnpm test", Some("Bash")),
                    seg("subagent", "2026-12-19T07:47:00.000Z", 60_000, "找出所有颜色变量", Some("Task"))
                 ],
                 "segmentsMerged": 0}
            ],
            "hints": [
                {"rule": "repeated_command", "severity": "warn",
                 "message": "pnpm test 跑了 6 次，每次 95s：先只跑改过的包", "taskId": "t_00000000000000000000000000000a02",
                 "runId": "r_000000000000000000000000cccc2222", "savingMs": 380_000, "savingUsd": null},
                {"rule": "slow_person", "severity": "info", "message": "等你回答用了 2 分钟",
                 "taskId": "t_00000000000000000000000000000a01", "runId": null, "savingMs": null, "savingUsd": null}
            ]
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(cols: usize, color: bool) -> String {
        let Ok(r) = Report::parse(&fixtures::report()) else {
            panic!("fixture parses")
        };
        plain(&render(&r, cols, color))
    }

    #[test]
    fn an_estimated_cost_says_why_it_is_one() {
        let mut v = fixtures::report();
        v["tasks"][0]["subtree"]["costIsEstimate"] = serde_json::json!(true);
        let Ok(r) = Report::parse(&v) else {
            panic!("fixture parses")
        };
        assert!(plain(&render(&r, 100, false)).contains("~$ 是估算"));
        assert!(!lines(100, false).contains("~$ 是估算"));
    }

    #[test]
    fn the_fixture_matches_the_protocol_snapshot() {
        let Ok(api) = captain_protocol::Api::get() else {
            panic!("api")
        };
        if let Err(e) = api.check_result("task.report", &fixtures::report()) {
            panic!("{e:?}");
        }
    }

    #[test]
    fn golden_100_columns_plain() {
        if std::env::var_os("CAPTAIN_BLESS").is_some() {
            let _ = std::fs::write(
                concat!(env!("CARGO_MANIFEST_DIR"), "/src/report_golden_100.txt"),
                format!("{}\n", lines(100, false)),
            );
            let _ = std::fs::write(
                concat!(env!("CARGO_MANIFEST_DIR"), "/src/report_golden_60.txt"),
                format!("{}\n", lines(60, false)),
            );
        }
        let out = lines(100, false);
        let want = include_str!("report_golden_100.txt");
        assert_eq!(out, want.trim_end(), "\n{out}");
        let narrow = lines(60, false);
        let want = include_str!("report_golden_60.txt");
        assert_eq!(narrow, want.trim_end(), "\n{narrow}");
    }

    #[test]
    fn no_line_is_wider_than_asked() {
        for cols in [40, 60, 80, 120] {
            for l in lines(cols, false).lines() {
                assert!(l.width() <= cols, "{cols}: {l:?} is {}", l.width());
            }
        }
    }

    #[test]
    fn without_colour_kinds_have_their_own_glyphs_and_with_colour_one() {
        let plain = lines(80, false);
        assert!(plain.contains('▓') && plain.contains('░'), "{plain}");
        let col = lines(80, true);
        assert!(!col.contains('▓'), "{col}");
    }

    #[test]
    fn ansi_only_adds_escape_codes() {
        let Ok(report) = Report::parse(&fixtures::report()) else {
            panic!("parse")
        };
        let rendered = render(&report, 80, true);
        let a = ansi(&rendered);
        assert!(a.contains("\x1b[35m"));
        let stripped: String = {
            let mut s = String::new();
            let mut esc = false;
            for c in a.chars() {
                match (esc, c) {
                    (false, '\x1b') => esc = true,
                    (true, 'm') => esc = false,
                    (true, _) => {}
                    (false, c) => s.push(c),
                }
            }
            s
        };
        assert_eq!(stripped, plain(&rendered));
    }

    #[test]
    fn helpers() {
        assert_eq!(dur(400), "0.4s");
        assert_eq!(dur(12_400), "12s");
        assert_eq!(dur(185_000), "3m05s");
        assert_eq!(dur(3_720_000), "1h02m");
        assert_eq!(count(850), "850");
        assert_eq!(count(12_345), "12.3k");
        assert_eq!(count(1_250_000), "1.2M");
        assert_eq!(money(0.004, false), "<$0.01");
        assert_eq!(money(1.5, true), "~$1.50");
        assert_eq!(epoch_ms("1970-01-02T00:00:01.5Z"), Some(86_400_000 + 1500));
        assert_eq!(epoch_ms("2026-12-19T07:40:02Z").map(|t| t % 1000), Some(0));
        assert_eq!(epoch_ms("nope"), None);
        assert_eq!(shares(&[90, 10, 0, 1], 10), vec![8, 1, 0, 1]);
        assert_eq!(shares(&[0, 0], 10), vec![0, 0]);
        assert_eq!(mini_bar(50, 100, 8), "████");
        assert_eq!(mini_bar(1, 100, 8), "▏");
        assert_eq!(short("r_000000000000000000000000aaaa1111"), "r_aaaa1111");
    }

    #[test]
    fn parser_labels_read_in_the_ui_language() {
        assert_eq!(local_label("waiting for input"), "等输入");
        assert_eq!(local_label("reply: Built it."), "回复：Built it.");
        assert_eq!(local_label("→ Bash ×2"), "调用 Bash ×2");
        assert_eq!(local_label("sleep 0.3"), "sleep 0.3");
    }

    #[test]
    fn an_empty_report_says_so() {
        let r = Report::default();
        assert_eq!(plain(&render(&r, 80, false)), "这个任务还没有报告");
    }
}
