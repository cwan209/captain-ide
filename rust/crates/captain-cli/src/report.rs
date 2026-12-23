//! The human form of `task.report`: where a task's time, tokens and money went, its subtree
//! included, as `capi task report` prints it (ANSI colour only on a terminal).
//!
//! Without colour every kind still reads apart: the stacked bar uses a different glyph per kind.

use unicode_width::UnicodeWidthStr;

mod kind;
mod lang;
mod runs;

use captain_client::report::figures::{count, dur, epoch_ms, money, pct, tokens};
pub use captain_client::report::{Hint, Kind, Report, Run, Segment, Task, Tokens, Totals};
use kind::{glyph, name, tone};
pub use lang::Lang;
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
pub fn render(r: &Report, lang: Lang, cols: usize, color: bool) -> Vec<RLine> {
    let cols = cols.max(40);
    let mut out: Vec<RLine> = Vec::new();
    let Some(root) = r.tasks.first() else {
        out.push(vec![p(
            lang.t("这个任务还没有报告", "This task has no report yet"),
            Tone::Dim,
        )]);
        return out;
    };
    if r.runs.is_empty() {
        out.push(vec![
            p("📊 ", Tone::Plain),
            p(cut(&root.title, cols.saturating_sub(3)), Tone::Head),
        ]);
        out.push(vec![p(
            lang.t(
                "还没开始执行：开始执行后，这里出现每个任务的时间线、LLM/工具/等待占比和花费。",
                "No agent has worked on it yet. After that, each task's timeline, its share of LLM, tool and waiting time, and its cost are here.",
            ),
            Tone::Dim,
        )]);
        out.push(Vec::new());
        tree(&mut out, r, lang, cols);
        return out;
    }
    header(&mut out, r, root, lang, cols, color);
    out.push(Vec::new());
    tree(&mut out, r, lang, cols);
    out.push(Vec::new());
    runs(&mut out, r, lang, cols);
    hints(&mut out, r, lang, cols);
    out
}

fn header(out: &mut Vec<RLine>, r: &Report, root: &Task, lang: Lang, cols: usize, color: bool) {
    let t = &root.subtree;
    out.push(vec![
        p("📊 ", Tone::Plain),
        p(cut(&root.title, cols.saturating_sub(3)), Tone::Head),
    ]);
    let agent = t.agent_ms();
    let mut facts = vec![
        format!("{} {}", lang.t("墙钟", "wall clock"), dur(t.wall_ms)),
        format!("{} {}", lang.t("agent 时间", "agent time"), dur(agent)),
        lang.count(t.runs, "次运行", "run"),
        lang.count(t.llm_calls, "次 LLM", "LLM call"),
        lang.count(t.tool_calls, "次工具", "tool call"),
    ];
    if r.tasks.len() > 1 {
        facts.push(lang.count(r.tasks.len(), "个任务", "task"));
    }
    wrap_words(out, &facts, " · ", cols, Tone::Plain);
    if agent > t.wall_ms && t.wall_ms > 0 {
        out.push(vec![p(
            cut(
                lang.t(
                    "（运行有重叠：并行子任务或等验收，agent 时间比墙钟长）",
                    "(runs overlap, so agent time is longer than the wall clock)",
                ),
                cols,
            ),
            Tone::Dim,
        )]);
    }
    let parts = t.by_kind();
    if agent == 0 {
        out.push(vec![p(
            lang.t("还没有运行记录", "Nothing is recorded yet"),
            Tone::Dim,
        )]);
    } else {
        let cells = shares(&parts, cols.min(72));
        let mut bar = Vec::new();
        for (k, n) in Kind::ALL.iter().zip(&cells) {
            if *n > 0 {
                let g = if color { '█' } else { glyph(*k) };
                bar.push(p(g.to_string().repeat(*n), tone(*k)));
            }
        }
        out.push(bar);
        let mut legend: Vec<RLine> = Vec::new();
        for (k, ms) in Kind::ALL.iter().zip(parts) {
            if ms > 0 {
                let g = if color { '█' } else { glyph(*k) };
                legend.push(vec![
                    p(g.to_string(), tone(*k)),
                    p(
                        format!(" {} {}% {}", name(*k, lang), pct(ms, agent), dur(ms)),
                        Tone::Plain,
                    ),
                ]);
            }
        }
        wrap_pieces(out, legend, "  ", cols);
    }
    spent(out, r, t, lang, cols);
}

/// Tokens and money, plan checks beside them.
fn spent(out: &mut Vec<RLine>, r: &Report, t: &Totals, lang: Lang, cols: usize) {
    let tk = &t.tokens;
    let facts = vec![
        format!("{} {}", lang.t("token 输入", "tokens in"), count(tk.input)),
        format!("{} {}", lang.t("输出", "out"), count(tk.output)),
        format!(
            "{} {}",
            lang.t("缓存读", "cache read"),
            count(tk.cache_read)
        ),
        format!(
            "{} {}",
            lang.t("缓存写", "cache write"),
            count(tk.cache_write)
        ),
        format!(
            "{} {}",
            lang.t("花费", "cost"),
            money(t.cost_usd, t.cost_is_estimate)
        ),
    ];
    wrap_words(out, &facts, " · ", cols, Tone::Plain);
    // The daemon keeps plan checks out of the runs and the subtree's figures (protocol 1.34.0).
    if let Some(plan) = r.planning.as_ref().filter(|x| x.runs > 0) {
        let est = plan.cost_is_estimate;
        let facts = [
            format!(
                "{}{} {}",
                lang.t("另有 ", "plus "),
                lang.count(plan.runs, "次计划检查", "plan check"),
                money(plan.cost_usd, est)
            ),
            format!(
                "{} {}",
                lang.t("加上共", "together"),
                money(t.cost_usd + plan.cost_usd, t.cost_is_estimate || est)
            ),
        ];
        wrap_words(out, &facts, " · ", cols, Tone::Plain);
    }
    if t.cost_is_estimate {
        out.push(vec![p(
            cut(
                lang.t(
                    "~$ 是估算：交互式会话只报估算花费，验收这类无头运行才有账单精确值",
                    "~$ is an estimate: only runs without a terminal, like checks, report the billed cost",
                ),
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

fn tree(out: &mut Vec<RLine>, r: &Report, lang: Lang, cols: usize) {
    let wide = cols >= WIDE;
    let right_w = if wide {
        TIME_W + PCT_W + TOK_W + COST_W + 4
    } else {
        TIME_W + COST_W + 2
    };
    let title_w = cols.saturating_sub(right_w).max(10);
    let (time, cost) = (lang.t("时间", "time"), lang.t("花费", "cost"));
    let head = if wide {
        format!(
            " {} {} {} {}",
            right(time, TIME_W),
            right("LLM", PCT_W),
            right(lang.t("读→写 token", "tokens r→w"), TOK_W),
            right(cost, COST_W),
        )
    } else {
        format!(" {} {}", right(time, TIME_W), right(cost, COST_W))
    };
    out.push(vec![p(
        format!(
            "{}{head}",
            left(
                &cut(lang.t("任务（含子任务）", "Task (with subtasks)"), title_w),
                title_w
            )
        ),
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
                right(&tokens(&s.tokens), TOK_W),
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

fn hints(out: &mut Vec<RLine>, r: &Report, lang: Lang, cols: usize) {
    out.push(Vec::new());
    if r.hints.is_empty() {
        out.push(vec![p(
            lang.t(
                "💡 没看出明显可以优化的地方",
                "💡 Nothing stands out to improve",
            ),
            Tone::Dim,
        )]);
        return;
    }
    out.push(vec![p(
        lang.t("💡 可以优化的地方", "💡 What could be better"),
        Tone::Head,
    )]);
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
            .map(|t| match lang {
                Lang::Zh => format!("［{}］", t.title),
                Lang::En => format!("[{}] ", t.title),
            })
            .unwrap_or_default();
        let mut line = vec![
            p(
                if warn { "  ⚠ " } else { "  ℹ " },
                if warn { Tone::Warn } else { Tone::Dim },
            ),
            p(format!("{task}{}", h.message), Tone::Plain),
        ];
        if !saving.is_empty() {
            let saving = saving.join(" / ");
            let said = match lang {
                Lang::Zh => format!("（约可省 {saving}）"),
                Lang::En => format!(" (could save about {saving})"),
            };
            line.push(p(said, Tone::Warn));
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
