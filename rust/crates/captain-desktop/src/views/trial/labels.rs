//! The words and looks the trial tab shows for a variant. Looks are semantic: only a passed
//! verdict is a success; failures read as caution, never as "needs you" (red is for that).

use super::model::{DiffStat, TrialView, Variant, Verify};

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
        return ("跑完/验收中…", Look::Plain);
    }
    match v.outcome.as_str() {
        "running" => ("运行中", Look::Plain),
        "finished" => ("完成", Look::Plain),
        "failed" => ("失败", Look::Caution),
        "over_budget" => ("超预算", Look::Caution),
        "stopped" => ("已停", Look::Dim),
        "asked" => ("等你", Look::Caution),
        _ => ("—", Look::Dim),
    }
}

#[must_use]
pub fn state_label(s: &str) -> &'static str {
    match s {
        "running" => "运行中",
        "done" => "跑完了，待选",
        "stopped" => "已停",
        "picked" => "已选",
        _ => "—",
    }
}

/// `通过 12/12`, `部分 10/12`, `命令挂`, or `—` before the verifier has spoken.
#[must_use]
pub fn verdict_label(v: Option<&Verify>) -> (String, Look) {
    let Some(v) = v else {
        return ("—".into(), Look::Dim);
    };
    if v.commands.as_deref() == Some("fail") {
        return ("命令挂".into(), Look::Caution);
    }
    let count = match (v.passed, v.total) {
        (Some(p), Some(t)) => format!(" {p}/{t}"),
        _ => String::new(),
    };
    match v.verdict.as_deref() {
        Some("pass") => (format!("通过{count}"), Look::Success),
        Some("partial") => (format!("部分{count}"), Look::Caution),
        Some("fail") => (format!("不过{count}"), Look::Caution),
        _ => ("—".into(), Look::Dim),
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
        Some(cap) => (format!("{} / 上限 {} ⚠", usd(c), usd(cap)), Look::Caution),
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
        |d| format!("{} 个文件 +{} −{}", d.files, d.insertions, d.deletions),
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
