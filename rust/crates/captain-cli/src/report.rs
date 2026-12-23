//! The human form of `task.report`: where a task's time, tokens and money went, its subtree
//! included, as `capi task report` prints it (ANSI colour only on a terminal).
//!
//! Without colour every kind still reads apart: the stacked bar uses a different glyph per kind.

use unicode_width::UnicodeWidthStr;

mod model;
mod runs;

pub use model::{Hint, Kind, Report, Run, Segment, Task, Tokens, Totals};
use runs::runs;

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
    crate::text::fit(s, w)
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
pub mod fixtures;
#[cfg(test)]
mod tests;
