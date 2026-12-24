//! What to make faster or cheaper: fixed rules over the segments, never a model's guess, so a hint
//! always points at something in the timeline the person can check.

// Percentages and minutes for people: f64's 52 bits are plenty.
#![allow(clippy::cast_precision_loss)]

use std::collections::HashMap;

use captain_core::{RunRole, Size, Task};

use super::build::Seg;
use super::model::{Hint, ReportRun, ReportTask, SegmentKind, Severity};

const MIN: u64 = 60_000;

/// The language the hints are written in (`task.report`'s `lang`, 1.36.0): the desktop app and
/// the CLI ask for theirs; a call that names none gets Chinese, as the protocol has it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Lang {
    #[default]
    Zh,
    En,
}

impl Lang {
    #[must_use]
    pub fn parse(s: Option<&str>) -> Self {
        if s == Some("en") { Self::En } else { Self::Zh }
    }

    fn pick(self, zh: String, en: String) -> String {
        match self {
            Self::Zh => zh,
            Self::En => en,
        }
    }
}

/// One run's view for the rules.
#[derive(Debug)]
pub struct RunView<'a> {
    pub run: &'a ReportRun,
    pub segs: &'a [Seg],
    pub task: Option<&'a Task>,
    /// A trial variant's run (§21.2): variants run side by side on purpose, so a second one is
    /// not rework (desktop acceptance 12/20).
    pub trial: bool,
    pub lang: Lang,
}

#[must_use]
pub fn hints(runs: &[RunView<'_>], root: Option<&ReportTask>, lang: Lang) -> Vec<Hint> {
    let mut out = Vec::new();
    for v in runs {
        repeated_tool(v, &mut out);
        slow_tool(v, &mut out);
        llm_as_script_runner(v, &mut out);
        failing_tool(v, &mut out);
        cache_rebuild(v, &mut out);
        big_model_small_task(v, &mut out);
        no_session_log(v, &mut out);
    }
    rework(runs, lang, &mut out);
    if let Some(r) = root {
        waiting_on_person(r, lang, &mut out);
    }
    out.sort_by(|a, b| {
        (b.severity == Severity::Warn)
            .cmp(&(a.severity == Severity::Warn))
            .then(b.saving_ms.unwrap_or(0).cmp(&a.saving_ms.unwrap_or(0)))
    });
    out
}

fn hint(v: &RunView<'_>, rule: &'static str, severity: Severity, message: String) -> Hint {
    Hint {
        rule,
        severity,
        message,
        task_id: v.run.task_id.clone(),
        run_id: Some(v.run.run_id.clone()),
        saving_ms: None,
        saving_usd: None,
    }
}

fn secs(ms: u64, lang: Lang) -> String {
    let (min, s) = (ms as f64 / 60_000.0, ms as f64 / 1000.0);
    match (ms >= MIN, lang) {
        (true, Lang::Zh) => format!("{min:.1} 分钟"),
        (true, Lang::En) => format!("{min:.1} min"),
        (false, Lang::Zh) => format!("{s:.0} 秒"),
        (false, Lang::En) => format!("{s:.0} s"),
    }
}

fn short(s: &str) -> String {
    let one: String = s.chars().take(60).collect();
    if s.chars().count() > 60 {
        format!("{one}…")
    } else {
        one
    }
}

/// When the run waited for the person, in start order.
fn waits_of(v: &RunView<'_>) -> Vec<(i64, i64)> {
    let mut waits: Vec<_> = v
        .segs
        .iter()
        .filter(|w| w.kind == SegmentKind::WaitPerson)
        .map(|w| (w.start, w.end))
        .collect();
    waits.sort_unstable();
    waits
}

/// A tool call's own time. One that asks the person covers the wait for the answer, which is no
/// time to save (Mac mini 12/23: "the same command ran 3 times" was three questions).
fn own_ms(waits: &[(i64, i64)], s: &Seg) -> u64 {
    let (mut waited, mut until) = (0, s.start);
    for (a, b) in waits {
        let (a, b) = (*a.max(&until), *b.min(&s.end));
        if b > a {
            waited += b - a;
            until = b;
        }
    }
    s.ms().saturating_sub(u64::try_from(waited).unwrap_or(0))
}

/// The same command or file, again and again: a test suite rerun after each small edit, a file
/// read five times because it fell out of context.
fn repeated_tool(v: &RunView<'_>, out: &mut Vec<Hint>) {
    let waits = waits_of(v);
    let mut by_key: HashMap<(&str, &str), (u64, u64, u64)> = HashMap::new();
    for s in v.segs.iter().filter(|s| s.kind == SegmentKind::Tool) {
        let (Some(tool), Some(key)) = (s.tool.as_deref(), s.key.as_deref()) else {
            continue;
        };
        let ms = own_ms(&waits, s);
        // Asking is not work done twice.
        if ms * 2 < s.ms() {
            continue;
        }
        let e = by_key.entry((tool, key)).or_default();
        e.0 += 1;
        e.1 += ms;
        e.2 = e.2.max(ms);
    }
    let mut found: Vec<_> = by_key.into_iter().collect();
    found.sort_by_key(|f| std::cmp::Reverse(f.1.1));
    for ((tool, key), (n, total, longest)) in found.into_iter().take(3) {
        // The parser's key starts with the tool's name; the message names it already.
        let key = key.strip_prefix(tool).map_or(key, str::trim_start);
        let reads = matches!(tool, "Read" | "Grep" | "Glob");
        if n < if reads { 4 } else { 3 } {
            continue;
        }
        // Quick `git status` calls, however many, are not worth a line: "saves about 0.0 s".
        if !reads && total < 20_000 {
            continue;
        }
        let l = v.lang;
        let (severity, message) = if reads {
            (
                Severity::Info,
                l.pick(
                    format!(
                        "{tool} {} 读了 {n} 次：内容反复掉出上下文。把要点写进 brief 或拆小任务，省 token。",
                        short(key)
                    ),
                    format!(
                        "{tool} {} read {n} times: it kept falling out of context. Put the gist in the brief or split the task to save tokens.",
                        short(key)
                    ),
                ),
            )
        } else {
            (
                if total >= 2 * MIN {
                    Severity::Warn
                } else {
                    Severity::Info
                },
                l.pick(
                    format!(
                        "同一条命令跑了 {n} 次，共 {}：`{}`。考虑只跑受影响的部分（增量/过滤测试），或交给 verify.commands 由 Quoll 在最后跑一次。",
                        secs(total, l),
                        short(key)
                    ),
                    format!(
                        "The same command ran {n} times, {} in all: `{}`. Run only what changed (incremental or filtered tests), or leave it to verify.commands so Quoll runs it once at the end.",
                        secs(total, l),
                        short(key)
                    ),
                ),
            )
        };
        let mut h = hint(v, "repeated_command", severity, message);
        if !reads {
            h.saving_ms = Some(total.saturating_sub(longest));
        }
        out.push(h);
    }
}

/// One script that takes minutes: worth caching, narrowing or moving out of the agent's loop.
fn slow_tool(v: &RunView<'_>, out: &mut Vec<Hint>) {
    let waits = waits_of(v);
    let slow: Vec<(u64, &Seg)> = v
        .segs
        .iter()
        .filter(|s| s.kind == SegmentKind::Tool && s.ms() >= 2 * MIN)
        .map(|s| (own_ms(&waits, s), s))
        .filter(|(ms, _)| *ms >= 2 * MIN)
        .collect();
    let Some((longest, worst)) = slow.iter().max_by_key(|(ms, _)| *ms) else {
        return;
    };
    let total: u64 = slow.iter().map(|(ms, _)| ms).sum();
    let mut h = hint(
        v,
        "slow_tool",
        Severity::Warn,
        v.lang.pick(
            format!(
                "{} 次工具调用各超过 2 分钟，共 {}；最慢 {}：`{}`。看能否缓存构建产物、缩小范围或并行。",
                slow.len(),
                secs(total, v.lang),
                secs(*longest, v.lang),
                short(&worst.label)
            ),
            format!(
                "{} took over 2 minutes, {} in all; the slowest {}: `{}`. See whether build output can be cached, the scope narrowed or the work run in parallel.",
                if slow.len() == 1 {
                    "One tool call".to_owned()
                } else {
                    format!("{} tool calls each", slow.len())
                },
                secs(total, v.lang),
                secs(*longest, v.lang),
                short(&worst.label)
            ),
        ),
    );
    h.saving_ms = None;
    out.push(h);
}

/// Model turns that only decide to run the next command: a fixed sequence a script could run
/// without paying for a turn each time.
fn llm_as_script_runner(v: &RunView<'_>, out: &mut Vec<Hint>) {
    let read = super::model::read_ratio(&v.run.model);
    let mut chain = 0u64;
    let mut best = (0u64, 0u64, 0.0f64);
    let mut cur = (0u64, 0u64, 0.0f64);
    let mut i = 0;
    while i + 1 < v.segs.len() {
        let s = &v.segs[i];
        let next = &v.segs[i + 1];
        let tiny = s.kind == SegmentKind::Llm
            && s.tokens.is_some_and(|t| t.output <= 120)
            && next.kind == SegmentKind::Tool
            && next.tool.as_deref() == Some("Bash");
        if tiny {
            chain += 1;
            cur.0 = chain;
            cur.1 += s.ms();
            cur.2 += s.tokens.map_or(0.0, |t| t.weight(read));
            i += 2;
            continue;
        }
        if s.kind == SegmentKind::Llm {
            if cur.0 > best.0 {
                best = cur;
            }
            chain = 0;
            cur = (0, 0, 0.0);
        }
        i += 1;
    }
    if cur.0 > best.0 {
        best = cur;
    }
    if best.0 >= 5 {
        let mut h = hint(
            v,
            "llm_runs_script",
            Severity::Info,
            v.lang.pick(
                format!(
                    "连续 {} 轮模型回复都很短、只是接着跑下一条 shell 命令（模型耗时 {}）。这段是确定性的，可以写成一个脚本让 agent 一次跑完。",
                    best.0,
                    secs(best.1, v.lang)
                ),
                format!(
                    "{} model turns in a row were short and only ran the next shell command ({} of model time). The sequence is fixed: a script could let the agent run it in one go.",
                    best.0,
                    secs(best.1, v.lang)
                ),
            ),
        );
        h.saving_ms = Some(best.1);
        out.push(h);
    }
}

fn failing_tool(v: &RunView<'_>, out: &mut Vec<Hint>) {
    let failed: Vec<&Seg> = v
        .segs
        .iter()
        .filter(|s| s.kind == SegmentKind::Tool && s.ok == Some(false))
        .collect();
    if failed.len() >= 3 {
        let waits = waits_of(v);
        let ms: u64 = failed.iter().map(|s| own_ms(&waits, s)).sum();
        out.push(hint(
            v,
            "failing_tools",
            Severity::Info,
            v.lang.pick(
                format!(
                    "{} 次工具调用失败（共 {}），例如 `{}`。常见原因：环境没装好、权限、路径不对，修好环境比让模型反复试更便宜。",
                    failed.len(),
                    secs(ms, v.lang),
                    short(&failed[0].label)
                ),
                format!(
                    "{} tool calls failed ({} in all), e.g. `{}`. Usual causes: a missing setup, permissions, a wrong path. Fixing the environment is cheaper than the model retrying.",
                    failed.len(),
                    secs(ms, v.lang),
                    short(&failed[0].label)
                ),
            ),
        ));
    }
}

/// Most of the input written to the cache again: the context was rebuilt (resume, compaction, a
/// cache that expired while the agent waited).
fn cache_rebuild(v: &RunView<'_>, out: &mut Vec<Hint>) {
    let t = v.run.totals.tokens;
    let all_in = t.total_in();
    if all_in >= 200_000 && t.cache_write * 3 >= all_in {
        out.push(hint(
            v,
            "cache_rebuild",
            Severity::Info,
            v.lang.pick(
                format!(
                    "输入 token 里 {:.0}% 是重写缓存（{} 万）：上下文被重建了多次（resume、压缩、等太久缓存过期）。等人或等子任务太久会让缓存过期。",
                    t.cache_write as f64 * 100.0 / all_in as f64,
                    t.cache_write / 10_000
                ),
                format!(
                    "{:.0}% of input tokens were cache writes ({}k): the context was rebuilt several times (resume, compaction, a cache that expired). Long waits on a person or on subtasks let the cache expire.",
                    t.cache_write as f64 * 100.0 / all_in as f64,
                    t.cache_write / 1000
                ),
            ),
        ));
    }
}

fn big_model_small_task(v: &RunView<'_>, out: &mut Vec<Hint>) {
    let model = v.run.model.to_lowercase();
    // An eval runs a model on purpose, to see what it is worth.
    if v.trial || !model.contains("opus") || v.run.role != RunRole::Worker {
        return;
    }
    let small = v.task.is_some_and(|t| t.size == Some(Size::S))
        || (v.run.totals.llm_calls > 0 && v.run.totals.llm_calls <= 8);
    if small {
        let mut h = hint(
            v,
            "big_model_small_task",
            Severity::Info,
            v.lang.pick(
                format!(
                    "小任务（{} 轮模型回复）用了 {}。这种可以试 sonnet 或 haiku，成本约降到 1/5–1/15。",
                    v.run.totals.llm_calls, v.run.model
                ),
                format!(
                    "A small task ({} model turns) ran on {}. Try sonnet or haiku for these: about 1/5 to 1/15 of the cost.",
                    v.run.totals.llm_calls, v.run.model
                ),
            ),
        );
        h.saving_usd = Some(v.run.totals.cost_usd * 0.8);
        out.push(h);
    }
}

fn no_session_log(v: &RunView<'_>, out: &mut Vec<Hint>) {
    // An agent that has just started has no log yet either.
    if v.run.source == super::model::Source::Events
        && v.run.started_at.is_some()
        && v.run.ended_at.is_some()
    {
        out.push(hint(
            v,
            "no_session_log",
            Severity::Info,
            v.lang.pick(
                "这次运行没有留下具体步骤，报告里只有它的总时间，分不出模型在想还是在跑命令。".to_owned(),
                "No record of what this agent did step by step: the report only has its total time, not how it splits into thinking and commands."
                    .to_owned(),
            ),
        ));
    }
}

fn waiting_on_person(root: &ReportTask, lang: Lang, out: &mut Vec<Hint>) {
    let t = &root.subtree;
    let agent = t.agent_ms();
    if agent >= 5 * MIN && t.wait_person_ms * 4 >= agent {
        out.push(Hint {
            rule: "waiting_on_person",
            severity: Severity::Warn,
            message: lang.pick(
                format!(
                    "{:.0}% 的 agent 时间在等你（{}）。常被问的权限可以在配置里预先允许，问题可以在 brief 里先答掉。",
                    t.wait_person_ms as f64 * 100.0 / agent as f64,
                    secs(t.wait_person_ms, lang)
                ),
                format!(
                    "{:.0}% of agent time was waiting on you ({}). Allow often-asked permissions in the config ahead of time, and answer likely questions in the brief.",
                    t.wait_person_ms as f64 * 100.0 / agent as f64,
                    secs(t.wait_person_ms, lang)
                ),
            ),
            task_id: Some(root.id.clone()),
            run_id: None,
            saving_ms: Some(t.wait_person_ms),
            saving_usd: None,
        });
    }
}

/// More than one worker run on one task: the work was done again (a merge conflict between
/// parallel siblings, a failed verification, a restart). Mac mini 12/19: two parallel subtasks both
/// wrote hello.sh and the second needed another worker to resolve the conflict. The runs do not say
/// which it was, so the hint names the reasons and gives no advice: it blamed a merge conflict for a
/// run the person had stopped (12/22).
fn rework(runs: &[RunView<'_>], lang: Lang, out: &mut Vec<Hint>) {
    let mut by_task: HashMap<&str, Vec<&RunView<'_>>> = HashMap::new();
    for v in runs {
        if v.run.role == RunRole::Worker
            && !v.trial
            && let Some(t) = v.run.task_id.as_deref()
        {
            by_task.entry(t).or_default().push(v);
        }
    }
    let mut found: Vec<_> = by_task.into_iter().filter(|(_, v)| v.len() > 1).collect();
    found.sort_by_key(|(id, _)| *id);
    for (task_id, vs) in found {
        // Runs come oldest first: the first did the work, the rest redid it.
        let extra = &vs[1..];
        let ms: u64 = extra.iter().map(|v| v.run.totals.wall_ms).sum();
        let usd: f64 = extra.iter().map(|v| v.run.totals.cost_usd).sum();
        let unnamed = lang.pick("这个子任务".into(), "This subtask".into());
        let title = vs[0].task.map_or(unnamed.as_str(), |t| t.title.as_str());
        out.push(Hint {
            rule: "rework",
            severity: Severity::Info,
            message: lang.pick(
                format!(
                    "「{}」先后跑了 {} 个 agent，后面 {} 个是接着做或重做，共 {}、${usd:.2}。常见原因：你停过它、验收没过，或者和别的子任务改了同一个文件。",
                    short(title),
                    vs.len(),
                    extra.len(),
                    secs(ms, lang)
                ),
                format!(
                    "\"{}\" took {} agents one after another; {} carried on or redid it, {} and ${usd:.2} in all. Usual reasons: you stopped it, it failed its check, or another subtask changed the same file.",
                    short(title),
                    vs.len(),
                    if extra.len() == 1 {
                        "the second".to_owned()
                    } else {
                        format!("the {} later ones", extra.len())
                    },
                    secs(ms, lang)
                ),
            ),
            task_id: Some(task_id.to_owned()),
            run_id: extra.last().map(|v| v.run.run_id.clone()),
            // Whether any of it could be saved depends on the reason, which nobody knows here.
            saving_ms: None,
            saving_usd: None,
        });
    }
}
