//! The report as horizontal time bars: one lane per run, each stretch of it placed at its real
//! time on an axis shared by the whole subtree, so who waited on whom reads at a glance.
//! Positions are fractions of the axis (0..=1); the view scales them to pixels.

use super::fmt::{epoch_ms, offset};
use super::model::{Kind, Report, Run};

#[derive(Debug, Clone, PartialEq)]
pub struct Bar {
    /// `None` for a kind this build does not know: drawn neutral, still hoverable.
    pub kind: Option<Kind>,
    pub from: f64,
    pub to: f64,
    /// Index into the run's `segments`, for the hover detail.
    pub segment: usize,
    pub failed: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Lane {
    pub run_id: String,
    pub task_id: Option<String>,
    /// The task's depth in the report's subtree, to indent the lane's caption.
    pub depth: usize,
    pub task_title: String,
    /// `执行 · sonnet` and the like: what the run was, never its id.
    pub caption: String,
    pub from: f64,
    pub to: f64,
    /// No end yet: the run is still going and its lane runs to now.
    pub live: bool,
    pub bars: Vec<Bar>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Tick {
    pub at: f64,
    pub label: String,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Timeline {
    pub start_ms: i64,
    pub span_ms: u64,
    pub lanes: Vec<Lane>,
    pub ticks: Vec<Tick>,
}

/// Axis steps a person reads without arithmetic: 1 s up to a day.
const STEPS_MS: [u64; 16] = [
    1_000, 2_000, 5_000, 10_000, 15_000, 30_000, 60_000, 120_000, 300_000, 600_000, 900_000,
    1_800_000, 3_600_000, 7_200_000, 21_600_000, 86_400_000,
];
/// At most this many ticks, so labels never crowd.
const MAX_TICKS: u64 = 6;

/// The runs in tree order (the report lists tasks parent first), each task's runs oldest first;
/// runs whose task is not in the report come last.
fn ordered(r: &Report) -> Vec<(&Run, usize, String)> {
    let mut out = Vec::new();
    let mut placed = std::collections::HashSet::new();
    for t in &r.tasks {
        let mut mine: Vec<&Run> = r
            .runs
            .iter()
            .filter(|x| x.task_id.as_deref() == Some(t.id.as_str()))
            .collect();
        mine.sort_by_key(|x| epoch_ms(&x.created_at).unwrap_or(i64::MAX));
        for x in mine {
            placed.insert(x.run_id.as_str());
            out.push((x, t.depth, t.title.clone()));
        }
    }
    for x in &r.runs {
        if !placed.contains(x.run_id.as_str()) {
            out.push((x, 0, String::new()));
        }
    }
    out
}

/// Where a run starts and ends; a run with no end runs to `now`, or to its last stretch.
fn bounds(x: &Run, now_ms: i64) -> Option<(i64, i64, bool)> {
    let start = epoch_ms(&x.created_at)
        .or_else(|| x.started_at.as_deref().and_then(epoch_ms))
        .or_else(|| x.segments.iter().filter_map(|s| epoch_ms(&s.start)).min())?;
    let last = x.segments.iter().filter_map(|s| epoch_ms(&s.end)).max();
    match x.ended_at.as_deref().and_then(epoch_ms) {
        Some(end) => Some((start, end.max(last.unwrap_or(end)).max(start), false)),
        None => Some((start, now_ms.max(last.unwrap_or(start)).max(start), true)),
    }
}

#[must_use]
pub fn layout(r: &Report, now_ms: i64) -> Timeline {
    let runs: Vec<_> = ordered(r)
        .into_iter()
        .filter_map(|(x, depth, title)| bounds(x, now_ms).map(|b| (x, depth, title, b)))
        .collect();
    let Some(start) = runs.iter().map(|(_, _, _, (s, _, _))| *s).min() else {
        return Timeline::default();
    };
    let end = runs
        .iter()
        .map(|(_, _, _, (_, e, _))| *e)
        .max()
        .unwrap_or(start);
    let span = u64::try_from(end - start).unwrap_or(0).max(1);
    #[allow(clippy::cast_precision_loss)]
    let at = |ms: i64| ((ms - start) as f64 / span as f64).clamp(0.0, 1.0);
    let lanes = runs
        .into_iter()
        .map(|(x, depth, task_title, (from, to, live))| Lane {
            run_id: x.run_id.clone(),
            task_id: x.task_id.clone(),
            depth,
            task_title,
            caption: caption(x),
            from: at(from),
            to: at(to),
            live,
            bars: x
                .segments
                .iter()
                .enumerate()
                .filter_map(|(i, s)| {
                    let (a, b) = (epoch_ms(&s.start)?, epoch_ms(&s.end)?);
                    Some(Bar {
                        kind: Kind::parse(&s.kind),
                        from: at(a),
                        to: at(b.max(a)),
                        segment: i,
                        failed: s.ok == Some(false),
                    })
                })
                .collect(),
        })
        .collect();
    Timeline {
        start_ms: start,
        span_ms: span,
        lanes,
        ticks: ticks(span),
    }
}

/// A run without a model of its own (headless trial runs) names the one its LLM calls used.
fn caption(x: &Run) -> String {
    let model = if x.model.is_empty() {
        x.segments
            .iter()
            .find_map(|s| s.model.as_deref())
            .unwrap_or("")
    } else {
        x.model.as_str()
    };
    [super::model::role_name(&x.role), model]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" · ")
}

/// Ticks from 0 at the smallest readable step that gives no more than [`MAX_TICKS`].
#[must_use]
pub fn ticks(span_ms: u64) -> Vec<Tick> {
    let step = STEPS_MS
        .iter()
        .copied()
        .find(|s| span_ms / s < MAX_TICKS)
        .unwrap_or_else(|| span_ms.div_ceil(MAX_TICKS).max(1));
    #[allow(clippy::cast_precision_loss)]
    (0..=span_ms / step)
        .map(|k| Tick {
            at: (k * step) as f64 / span_ms.max(1) as f64,
            label: offset(i64::try_from(k * step).unwrap_or(i64::MAX)),
        })
        .collect()
}
