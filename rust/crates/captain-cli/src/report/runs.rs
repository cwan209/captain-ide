//! The runs of a task, a line each with what filled its time.

use unicode_width::UnicodeWidthStr as _;

use super::kind::{icon, tone};
use super::{
    COST_W, Kind, Lang, RLine, Report, Run, TIME_W, TOK_W, Tone, WIDE, cut, dur, epoch_ms, left,
    mini_bar, money, p, rel, right, tokens,
};

pub(super) fn runs(out: &mut Vec<RLine>, r: &Report, lang: Lang, cols: usize) {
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
            run(out, x, lang, cols);
        }
    }
    let rest: Vec<&Run> = r
        .runs
        .iter()
        .filter(|x| !placed.contains(x.run_id.as_str()))
        .collect();
    if !rest.is_empty() {
        out.push(vec![p(lang.t("── 其他运行", "── Other runs"), Tone::Head)]);
        for x in rest {
            run(out, x, lang, cols);
        }
    }
}

fn run(out: &mut Vec<RLine>, x: &Run, lang: Lang, cols: usize) {
    const BAR_W: usize = 8;
    let t = &x.totals;
    let mut facts = vec![
        x.role.clone(),
        x.model.clone(),
        state_name(&x.state, lang).to_owned(),
        dur(t.agent_ms()),
    ];
    let tk = tokens(&t.tokens);
    if !tk.is_empty() {
        facts.push(tk);
    }
    facts.push(money(t.cost_usd, t.cost_is_estimate));
    if x.source == "events" {
        facts.push(
            lang.t("只有 Captain 的记录", "only Captain's records")
                .into(),
        );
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
        let (icon, tone) = kind.map_or(("❔", Tone::Plain), |k| (icon(k), tone(k)));
        let mut label = local_label(&s.label, lang);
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
                        right(&s.tokens.as_ref().map(tokens).unwrap_or_default(), TOK_W),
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
        out.push(vec![p(
            lang.t("  （没有分段记录）", "  (no timeline was recorded)"),
            Tone::Dim,
        )]);
    }
    if x.segments_merged > 0 {
        let n = x.segments_merged;
        let said = match lang {
            Lang::Zh => format!("  …另有 {n} 个短片段并进了相邻的段"),
            Lang::En => format!("  …{n} short pieces are counted in the ones beside them"),
        };
        out.push(vec![p(cut(&said, cols), Tone::Dim)]);
    }
}

/// The session-log parser labels in English; the few fixed forms read better in the UI's words.
pub(super) fn local_label(label: &str, lang: Lang) -> String {
    if lang == Lang::En {
        return label.to_owned();
    }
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

fn state_name(s: &str, lang: Lang) -> &str {
    if lang == Lang::En {
        return match s {
            "waiting_permission" => "waiting for permission",
            "exited" => "ended",
            "killed" => "stopped",
            other => other,
        };
    }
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
pub(super) fn short(id: &str) -> String {
    match id.split_once('_') {
        Some((pre, rest)) if rest.len() > 8 => format!("{pre}_{}", &rest[rest.len() - 8..]),
        _ => id.to_owned(),
    }
}
