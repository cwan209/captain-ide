//! Captain's records and the runs' session steps → a report. Pure: the caller reads everything.

use std::collections::{BTreeMap, HashMap};

use captain_adapters::{SessionStep, StepKind};
use captain_core::{Ask, Run, RunRole, Task};

use super::model::{ReportRun, ReportTask, Segment, SegmentKind, Source, Tokens, Totals};
use crate::clock::{iso_from_ms, ms_from_iso};

/// Default for `maxSegmentsPerRun`: a long worker makes thousands of calls.
pub const DEFAULT_MAX_SEGMENTS: usize = 400;

/// Segments in one report over all its runs, at about 250 bytes each: what a reply can carry with
/// room to spare (12/22: 30 workers of 1300 steps made 19 MB).
const MAX_SEGMENTS: usize = 20_000;

/// Segments each of `runs` runs may show when up to `asked` are wanted.
#[must_use]
pub fn segments_per_run(asked: usize, runs: usize) -> usize {
    asked.min(MAX_SEGMENTS / runs.max(1))
}

/// One run and what was read about it.
#[derive(Debug, Clone)]
pub struct RunInput {
    pub run: Run,
    /// `None`: the session log could not be found or read.
    pub steps: Option<Vec<SessionStep>>,
    /// Asks this run raised.
    pub asks: Vec<Ask>,
}

#[derive(Debug, Clone)]
pub struct TaskInput {
    pub task: Task,
    pub depth: u64,
}

/// A segment before it is put on the wire, times in ms.
#[derive(Debug, Clone)]
pub struct Seg {
    pub kind: SegmentKind,
    pub start: i64,
    pub end: i64,
    pub label: String,
    pub tool: Option<String>,
    pub model: Option<String>,
    pub tokens: Option<Tokens>,
    pub ok: Option<bool>,
    pub key: Option<String>,
    pub merged: u64,
    /// Merged from more than one kind; `kind` is then the one that took longer.
    pub mixed: bool,
}

impl Seg {
    pub fn new(kind: SegmentKind, start: i64, end: i64, label: impl Into<String>) -> Self {
        Self {
            kind,
            start,
            end: end.max(start),
            label: label.into(),
            tool: None,
            model: None,
            tokens: None,
            ok: None,
            key: None,
            merged: 1,
            mixed: false,
        }
    }

    #[allow(clippy::cast_sign_loss)]
    #[must_use]
    pub fn ms(&self) -> u64 {
        (self.end - self.start).max(0) as u64
    }
}

const fn kind_of(k: StepKind) -> SegmentKind {
    match k {
        StepKind::Llm => SegmentKind::Llm,
        StepKind::Tool => SegmentKind::Tool,
        StepKind::Subagent => SegmentKind::Subagent,
        StepKind::Idle => SegmentKind::Idle,
    }
}

/// The run's span: created until ended, or until now while it lives.
fn span_of(run: &Run, now: i64) -> (i64, i64) {
    let start = ms_from_iso(&run.created_at).unwrap_or(now);
    let end = run
        .ended_at
        .as_deref()
        .and_then(ms_from_iso)
        .unwrap_or(now)
        .max(start);
    (start, end)
}

/// The segments of one run, in start order, clipped to its span.
#[must_use]
pub fn segments_of(input: &RunInput, now: i64) -> Vec<Seg> {
    let run = &input.run;
    let (start, end) = span_of(run, now);
    let started = run.started_at.as_deref().and_then(ms_from_iso);
    let mut out = Vec::new();
    if let Some(s) = started
        && s > start
    {
        out.push(Seg::new(SegmentKind::Captain, start, s, "启动 agent"));
    }
    let from = started.unwrap_or(start);
    match &input.steps {
        Some(steps) => {
            for st in steps {
                let (Some(a), Some(b)) = (ms_from_iso(&st.start), ms_from_iso(&st.end)) else {
                    continue;
                };
                // A resumed session's log holds earlier runs too: only this run's window counts.
                if a < from - 1000 || a > end {
                    continue;
                }
                // A leader between turns waits for its subtasks, not for the person.
                let label = if st.kind == StepKind::Idle && run.role == RunRole::Leader {
                    "waiting for subtasks".to_owned()
                } else {
                    st.label.clone()
                };
                let mut s = Seg::new(kind_of(st.kind), a.max(from), b.min(end), label);
                s.tool.clone_from(&st.tool);
                s.model.clone_from(&st.model);
                s.tokens = st.tokens.map(Tokens::from);
                s.ok = st.ok;
                s.key.clone_from(&st.key);
                out.push(s);
            }
        }
        None => {
            if let Some(s) = started {
                out.push(Seg::new(
                    SegmentKind::Llm,
                    s,
                    end,
                    "工作中（具体步骤没有记录）",
                ));
            }
        }
    }
    for ask in &input.asks {
        if ask.route_to != "user" {
            continue;
        }
        let Some(a) = ms_from_iso(&ask.created_at) else {
            continue;
        };
        let b = ask
            .answered_at
            .as_deref()
            .and_then(ms_from_iso)
            .unwrap_or(end)
            .min(end);
        let first = ask.body.lines().next().unwrap_or("").chars().take(100);
        out.push(Seg::new(
            SegmentKind::WaitPerson,
            a.max(start),
            b,
            format!("等人：{}", first.collect::<String>()),
        ));
    }
    out.sort_by_key(|s| (s.start, s.kind));
    if input.steps.is_some() {
        let gaps = gaps(&out, from, end);
        out.extend(gaps);
        out.sort_by_key(|s| (s.start, s.kind));
    }
    out
}

/// Shortest stretch nothing covers that the timeline shows as its own idle line. The totals count
/// every uncovered instant as idle; without these lines a run's rows didn't add up to its span
/// (Mac mini 12/19: a worker's 16 s wait for its verifier was in the totals only).
const MIN_GAP_MS: i64 = 2000;

fn gaps(segs: &[Seg], from: i64, end: i64) -> Vec<Seg> {
    let mut out = Vec::new();
    let mut covered = from;
    for s in segs.iter().filter(|s| s.end > s.start) {
        if s.start - covered >= MIN_GAP_MS {
            out.push(Seg::new(SegmentKind::Idle, covered, s.start, "空闲"));
        }
        covered = covered.max(s.end);
    }
    if end - covered >= MIN_GAP_MS {
        out.push(Seg::new(
            SegmentKind::Idle,
            covered,
            end,
            "做完了，等结束（验收、下一条消息）",
        ));
    }
    out
}

/// Each instant of `[start, end)` goes to the first kind (in precedence order) covering it;
/// instants no segment covers are idle.
#[must_use]
pub fn split_time(segs: &[Seg], start: i64, end: i64) -> Totals {
    let mut t = Totals::default();
    if end <= start {
        return t;
    }
    // Where a segment begins or ends. Going through them once keeps a run of 20,000 steps quick.
    let mut edges: Vec<(i64, SegmentKind, bool)> = Vec::new();
    for s in segs {
        let (a, b) = (s.start.clamp(start, end), s.end.clamp(start, end));
        if b > a {
            edges.push((a, s.kind, true));
            edges.push((b, s.kind, false));
        }
    }
    edges.sort_unstable_by_key(|e| e.0);
    let mut open: BTreeMap<SegmentKind, usize> = BTreeMap::new();
    let mut at = start;
    for (next, kind, begins) in edges.into_iter().chain([(end, SegmentKind::Idle, true)]) {
        if next > at {
            let first = open.iter().find(|(_, n)| **n > 0);
            let covering = first.map_or(SegmentKind::Idle, |(k, _)| *k);
            #[allow(clippy::cast_sign_loss)]
            t.add_kind(covering, (next - at) as u64);
            at = next;
        }
        let n = open.entry(kind).or_default();
        *n = if begins { *n + 1 } else { n.saturating_sub(1) };
    }
    #[allow(clippy::cast_sign_loss)]
    {
        t.wall_ms = (end - start) as u64;
    }
    t
}

/// Merge neighbours until at most `max` segments remain, those that cover the least time first.
/// Returns how many segments were merged away. Waits on the person always stay.
#[must_use]
pub fn merge_down(segs: &mut Vec<Seg>, max: usize) -> u64 {
    let before = segs.len();
    while segs.len() > max {
        let mut pairs: Vec<(i64, usize)> = segs
            .windows(2)
            .enumerate()
            .filter_map(|(i, w)| Some((loss(&w[0], &w[1])?, i)))
            .collect();
        if pairs.is_empty() {
            break;
        }
        pairs.sort_unstable();
        // A part of them per round, so that a long step is not merged before the short ones are.
        pairs.truncate(pairs.len().div_ceil(4).min(segs.len() - max));
        let mut second = vec![false; segs.len()];
        for (_, i) in pairs {
            // Each segment is in one pair per round.
            if !second[i] && !second.get(i + 2).copied().unwrap_or(false) {
                second[i + 1] = true;
            }
        }
        let mut out: Vec<Seg> = Vec::with_capacity(segs.len());
        for (s, second) in segs.drain(..).zip(second) {
            match out.last_mut() {
                Some(last) if second => absorb(last, &s),
                _ => out.push(s),
            }
        }
        *segs = out;
    }
    (before - segs.len()) as u64
}

/// What merging two neighbours hides, in ms: the time they cover, more when they differ. A model
/// turn goes with the tool call after it, since a long run has few neighbours of one kind; a failed
/// step or an idle stretch only when little else is left. `None`: never merged.
fn loss(a: &Seg, b: &Seg) -> Option<i64> {
    if a.kind == SegmentKind::WaitPerson || b.kind == SegmentKind::WaitPerson {
        return None;
    }
    let idle = |s: &Seg| s.kind == SegmentKind::Idle;
    let failed = |s: &Seg| s.ok == Some(false);
    let apart = if idle(a) != idle(b) || failed(a) != failed(b) {
        100
    } else if a.mixed || b.mixed || a.kind != b.kind {
        3
    } else {
        1
    };
    Some((a.end.max(b.end) - a.start).max(1) * apart)
}

fn absorb(into: &mut Seg, s: &Seg) {
    into.mixed |= s.mixed || into.kind != s.kind;
    if s.ms() > into.ms() {
        into.kind = s.kind;
    }
    into.end = into.end.max(s.end);
    into.merged += s.merged;
    if into.tool != s.tool {
        into.tool = None;
    }
    if into.model != s.model {
        into.model = None;
    }
    into.tokens = match (into.tokens, s.tokens) {
        (Some(mut a), Some(b)) => {
            a.add(&b);
            Some(a)
        }
        (a, b) => a.or(b),
    };
    into.ok = match (into.ok, s.ok) {
        (Some(false), _) | (_, Some(false)) => Some(false),
        (a, b) => a.or(b),
    };
    into.key = None;
    let what = into.tool.as_deref().map_or_else(
        || match into.kind {
            _ if into.mixed => "模型回复和工具调用".to_owned(),
            SegmentKind::Llm => "模型回复".to_owned(),
            SegmentKind::Tool => "工具调用".to_owned(),
            SegmentKind::Subagent => "子 agent".to_owned(),
            SegmentKind::Idle => "空闲".to_owned(),
            SegmentKind::Captain => "Captain 步骤".to_owned(),
            SegmentKind::WaitPerson => "等人".to_owned(),
        },
        str::to_owned,
    );
    into.label = format!("{} 次{what}（合并）", into.merged);
}

/// One run on the wire, plus its raw segments for the hint rules.
#[must_use]
pub fn build_run(input: &RunInput, now: i64, max_segments: usize) -> (ReportRun, Vec<Seg>) {
    let run = &input.run;
    let (start, end) = span_of(run, now);
    let segs = segments_of(input, now);
    let mut totals = split_time(&segs, start, end);
    totals.runs = 1;
    for s in &segs {
        match s.kind {
            SegmentKind::Llm if s.tokens.is_some() => totals.llm_calls += 1,
            SegmentKind::Tool | SegmentKind::Subagent => totals.tool_calls += 1,
            _ => {}
        }
        if let Some(t) = &s.tokens {
            totals.tokens.add(t);
        }
    }
    totals.cost_usd = run.cost_usd.unwrap_or(0.0);
    totals.cost_is_estimate = run.cost_is_estimate || run.cost_usd.is_none();
    let read = super::model::read_ratio(&run.model);
    let total_weight = totals.tokens.weight(read);
    let (startup, rewarm) = super::startup::startup_of(&segs, &totals, run.cost_usd, read);
    let mut shown = segs.clone();
    let merged = merge_down(&mut shown, max_segments.max(10));
    let segments = shown
        .iter()
        .map(|s| {
            let cost = s.tokens.and_then(|t| {
                (total_weight > 0.0 && run.cost_usd.is_some())
                    .then(|| round_usd(totals.cost_usd * t.weight(read) / total_weight))
            });
            Segment {
                kind: s.kind,
                start: iso_from_ms(s.start),
                end: iso_from_ms(s.end),
                ms: s.ms(),
                label: s.label.clone(),
                tool: s.tool.clone(),
                model: s.model.clone(),
                tokens: s.tokens,
                cost_usd: cost,
                ok: s.ok,
                merged: (s.merged > 1).then_some(s.merged),
            }
        })
        .collect();
    let out = ReportRun {
        run_id: run.id.clone(),
        task_id: run.task_id.clone(),
        role: run.role,
        model: run.model.clone(),
        state: run.state,
        created_at: run.created_at.clone(),
        started_at: run.started_at.clone(),
        ended_at: run.ended_at.clone(),
        source: if input.steps.is_some() {
            Source::Transcript
        } else {
            Source::Events
        },
        startup,
        rewarm,
        context: None,
        totals,
        segments,
        segments_merged: merged,
    };
    (out, segs)
}

fn round_usd(v: f64) -> f64 {
    (v * 1_000_000.0).round() / 1_000_000.0
}

/// A task's own runs: totals, first start, last end, ids.
type Own = (Totals, Option<i64>, Option<i64>, Vec<String>);

/// Tasks in tree order with own and subtree totals. `tasks` is depth first, parents first.
#[must_use]
pub fn build_tasks(tasks: &[TaskInput], runs: &[ReportRun], now: i64) -> Vec<ReportTask> {
    let mut own: HashMap<&str, Own> = HashMap::new();
    for r in runs {
        let Some(tid) = r.task_id.as_deref() else {
            continue;
        };
        let e = own.entry(tid).or_default();
        e.0.add(&r.totals);
        let a = ms_from_iso(&r.created_at);
        let b = r.ended_at.as_deref().and_then(ms_from_iso).or(Some(now));
        e.1 = min_opt(e.1, a);
        e.2 = max_opt(e.2, b);
        e.3.push(r.run_id.clone());
    }
    let mut out: Vec<ReportTask> = tasks
        .iter()
        .map(|t| {
            let (mut totals, a, b, ids) = own.remove(t.task.id.as_str()).unwrap_or_default();
            totals.wall_ms = wall(a, b);
            ReportTask {
                id: t.task.id.clone(),
                parent_id: t.task.parent_id.clone(),
                depth: t.depth,
                title: t.task.title.clone(),
                intent: t.task.intent,
                start: a.map(iso_from_ms),
                end: b.map(iso_from_ms),
                subtree: totals.clone(),
                own: totals,
                run_ids: ids,
            }
        })
        .collect();
    // Children come after their parent: fold from the back so each parent sees finished children.
    for i in (0..out.len()).rev() {
        let Some(pid) = out[i].parent_id.clone() else {
            continue;
        };
        let Some(p) = out[..i].iter().rposition(|t| t.id == pid) else {
            continue;
        };
        let child = out[i].clone();
        let parent = &mut out[p];
        parent.subtree.add(&child.subtree);
        let a = min_opt(
            parent.start.as_deref().and_then(ms_from_iso),
            child.start.as_deref().and_then(ms_from_iso),
        );
        let b = max_opt(
            parent.end.as_deref().and_then(ms_from_iso),
            child.end.as_deref().and_then(ms_from_iso),
        );
        parent.start = a.map(iso_from_ms);
        parent.end = b.map(iso_from_ms);
        parent.subtree.wall_ms = wall(a, b);
    }
    out
}

fn min_opt(a: Option<i64>, b: Option<i64>) -> Option<i64> {
    match (a, b) {
        (Some(x), Some(y)) => Some(x.min(y)),
        (x, y) => x.or(y),
    }
}

fn max_opt(a: Option<i64>, b: Option<i64>) -> Option<i64> {
    match (a, b) {
        (Some(x), Some(y)) => Some(x.max(y)),
        (x, y) => x.or(y),
    }
}

#[allow(clippy::cast_sign_loss)]
fn wall(a: Option<i64>, b: Option<i64>) -> u64 {
    match (a, b) {
        (Some(a), Some(b)) if b > a => (b - a) as u64,
        _ => 0,
    }
}
