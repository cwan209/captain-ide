//! The words and looks the trial tab shows for a variant. Looks are semantic: only a passed
//! verdict is a success; failures read as caution, never as "needs you" (red is for that).

use super::model::{DiffStat, TrialView, Variant, Verify};
use crate::{t, tf};

/// How a label should look; the view maps it to the app's tone tokens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Look {
    Success,
    Caution,
    Plain,
    Dim,
}

/// `opus:high`, or the model alone.
#[must_use]
pub fn model_effort(v: &Variant) -> String {
    match &v.effort {
        Some(e) if !e.is_empty() => format!("{}:{e}", v.model),
        _ => v.model.clone(),
    }
}

/// The worker ended and the checks are still at it: the daemon keeps the outcome `running` until
/// the verdict, but already gives the worker's time.
#[must_use]
pub fn verifying(v: &Variant) -> bool {
    v.outcome == "running" && v.duration_sec.is_some()
}

#[must_use]
pub fn outcome_label(v: &Variant) -> (&'static str, Look) {
    if verifying(v) {
        return (t!("跑完/验收中…", "Finished/in acceptance…"), Look::Plain);
    }
    match v.outcome.as_str() {
        "running" => (t!("运行中", "Running"), Look::Plain),
        "finished" => (t!("完成", "Done"), Look::Plain),
        "failed" => (t!("失败", "Failed"), Look::Caution),
        "over_budget" => (t!("超预算", "Over budget"), Look::Caution),
        "stopped" => (t!("已停", "Stopped"), Look::Dim),
        "asked" => (t!("等你", "Needs you"), Look::Caution),
        _ => ("—", Look::Dim),
    }
}

/// `通过 12/12`, `部分 10/12`, `命令挂`, or `—` before the verifier has spoken.
#[must_use]
pub fn verdict_label(v: Option<&Verify>) -> (String, Look) {
    let Some(v) = v else {
        return ("—".into(), Look::Dim);
    };
    if v.commands.as_deref() == Some("fail") {
        return (t!("命令挂", "Command failed").into(), Look::Caution);
    }
    let count = match (v.passed, v.total) {
        (Some(p), Some(t)) => format!(" {p}/{t}"),
        _ => String::new(),
    };
    match v.verdict.as_deref() {
        Some("pass") => (tf!("通过{count}", "Pass{count}"), Look::Success),
        Some("partial") => (tf!("部分{count}", "Partial{count}"), Look::Caution),
        Some("fail") => (tf!("不过{count}", "Fail{count}"), Look::Caution),
        _ => ("—".into(), Look::Dim),
    }
}

/// A variant's verdict: `没改动` when the daemon failed it for changing nothing (no verifier ran, so
/// no counts), `没有结论` when it finished and nobody judged it, else [`verdict_label`].
#[must_use]
pub fn variant_verdict_label(v: &Variant) -> (String, Look) {
    let failed_bare = v
        .verify
        .as_ref()
        .is_some_and(|x| x.verdict.as_deref() == Some("fail") && x.total.is_none());
    if failed_bare && v.diff.as_ref().is_some_and(|d| d.files == 0) {
        return (t!("没改动", "No changes").into(), Look::Caution);
    }
    // The verifier said nothing, or nobody could look: "Done" read like a result.
    match verdict_label(v.verify.as_ref()) {
        (_, Look::Dim) if v.outcome == "finished" => {
            (t!("没有结论", "No verdict").into(), Look::Caution)
        }
        label => label,
    }
}

/// `$0.42`; small amounts keep a third decimal (a haiku variant costs cents).
#[must_use]
pub fn usd(amount: f64) -> String {
    if amount >= 100.0 {
        format!("${amount:.0}")
    } else if amount >= 0.1 {
        format!("${amount:.2}")
    } else {
        format!("${amount:.3}")
    }
}

/// `$0.42`, with `/ cap $0.50 ⚠` when the variant went over its cap.
#[must_use]
pub fn cost_label(v: &Variant) -> (String, Look) {
    let Some(c) = v.cost_usd else {
        return ("—".into(), Look::Dim);
    };
    match v.cap_usd.filter(|_| v.over_cap) {
        Some(cap) => (
            tf!("{} / 上限 {} ⚠", "{} / cap {} ⚠", usd(c), usd(cap)),
            Look::Caution,
        ),
        None => (usd(c), Look::Plain),
    }
}

/// `14m`, `52s`, `1h05`.
#[must_use]
pub fn duration(sec: Option<f64>) -> String {
    let Some(s) = sec else {
        return "—".into();
    };
    let s = s.max(0.0).round();
    if s < 60.0 {
        format!("{s:.0}s")
    } else if s < 600.0 {
        // 62 and 88 seconds are not the same `1m`.
        format!("{:.0}m{:02.0}s", (s / 60.0).floor(), s % 60.0)
    } else if s < 3600.0 {
        format!("{:.0}m", (s / 60.0).floor())
    } else {
        let m = (s / 60.0).floor();
        format!("{:.0}h{:02.0}", (m / 60.0).floor(), m % 60.0)
    }
}

#[must_use]
pub fn diff_label(d: Option<&DiffStat>) -> String {
    d.map_or_else(
        || "—".into(),
        |d| {
            format!(
                "{} +{} −{}",
                crate::ui::language::files(u64::from(d.files)),
                d.insertions,
                d.deletions
            )
        },
    )
}

/// The variant to suggest: the cheapest whose verdict passed (§21.3's example rule).
#[must_use]
pub fn best(t: &TrialView) -> Option<u32> {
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

/// The task's own work passed too and cost no more than the best version.
#[must_use]
pub fn own_is_best(t: &TrialView, own_cost: Option<f64>) -> bool {
    let passed = t
        .baseline
        .as_ref()
        .and_then(|b| b.verdict.as_ref())
        .is_some_and(|v| v.verdict == "pass");
    let cheapest = best(t)
        .and_then(|n| t.variants.iter().find(|v| v.variant == n))
        .and_then(|v| v.cost_usd);
    passed
        && match (own_cost, cheapest) {
            (Some(own), Some(c)) => own <= c,
            (_, None) => best(t).is_none(),
            (None, Some(_)) => false,
        }
}

/// The longest verifier summary a card shows; the rest is cut with an ellipsis.
const SUMMARY_CHARS: usize = 120;

/// A verifier's report for a card: terminal colour codes and empty lines dropped, at most `most`
/// lines of [`SUMMARY_CHARS`] each, an ellipsis where something is left out. Verifiers paste
/// command output, colours included.
#[must_use]
pub fn report_lines(text: &str, most: usize) -> Vec<String> {
    let mut plain = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            if chars.peek() == Some(&'[') {
                chars.next();
                // A CSI sequence ends at its first letter.
                for d in chars.by_ref() {
                    if d.is_ascii_alphabetic() {
                        break;
                    }
                }
            }
            continue;
        }
        plain.push(c);
    }
    let all: Vec<&str> = plain
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    let shown = all.iter().take(most).enumerate();
    shown
        .map(|(i, line)| {
            let mut out: String = line.chars().take(SUMMARY_CHARS).collect();
            let last = i + 1 == most && all.len() > most;
            if last || line.chars().count() > SUMMARY_CHARS {
                out.push('…');
            }
            out
        })
        .collect()
}

/// The #0 verdict is the task's own last check, not this eval's verifier: say so, and say why
/// the counts differ when they do (Mac mini 12/21: #0 9/9 beside variants at 8/8).
#[must_use]
pub fn whose_check(b: &super::model::Baseline, eval_total: Option<u32>) -> String {
    let own = b.verdict.as_ref().and_then(|v| v.total);
    match (own, eval_total) {
        (Some(o), Some(e)) if o != e => tf!(
            "任务自己上次的验收，按 {o} 项算；这次评测按 {e} 项",
            "The task's own last check, {o} items; this eval counted {e}"
        ),
        _ => t!("任务自己上次的验收", "The task's own last check").into(),
    }
}
