//! The report's one list (Luke 12/22): a row per run, and three ways to look at the same bars.
//! 时间线 puts every stretch at its real time, 时长 pushes the stretches together so rows compare by
//! length, 花费 shows what the run's money went on. A bar knows its place in all three, so the view
//! can slide it from one to the next. Platform-free; `list_view` paints it.

use std::collections::{BTreeSet, HashMap};

use super::costs::{Part, breakdown, run_parts};
use super::fmt::{dur, epoch_ms, pct, small_money};
use super::ledger::{active_ms, kind_phrase, run_model};
use super::model::{Kind, Report, Run, Totals, role_name};
use super::timeline::{Lane, layout};
use crate::tf;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum View {
    #[default]
    Line,
    Time,
    Cost,
}

impl View {
    pub const ALL: [Self; 3] = [Self::Line, Self::Time, Self::Cost];

    #[must_use]
    pub fn index(self) -> usize {
        Self::ALL.iter().position(|v| *v == self).unwrap_or(0)
    }
}

/// What the bars show: the view, and whether 时长 counts idle time.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct Mode {
    pub view: View,
    pub idle: bool,
}

/// What a bar stands for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum What {
    /// The run from start to end: a thin line under its stretches.
    Life,
    /// A stretch: its kind (`None`: one this build does not know) and its index in `segments`.
    Stretch(Option<Kind>, usize),
    /// Time of one kind, for a run whose stretches nobody recorded.
    Sum(Kind, u64),
    /// Money.
    Money(Part, f64),
}

/// Left edge and width, as shares of the row (0..=1).
type Span = (f64, f64);

#[derive(Debug, Clone, PartialEq)]
pub struct Bar {
    pub what: What,
    pub failed: bool,
    line: Option<Span>,
    time: Option<Span>,
    /// As `time`, with idle counted.
    time_idle: Option<Span>,
    cost: Option<Span>,
}

/// Where a bar is drawn.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Place {
    pub left: f64,
    pub width: f64,
    pub alpha: f64,
    /// 1 = the full height of the row, 0 = the thin line of a wait.
    pub tall: f64,
}

impl Place {
    /// The place `t` (0..=1) of the way from here to `to`.
    #[must_use]
    pub fn towards(self, to: Self, t: f64) -> Self {
        let mix = |a: f64, b: f64| a + (b - a) * t;
        Self {
            left: mix(self.left, to.left),
            width: mix(self.width, to.width),
            alpha: mix(self.alpha, to.alpha),
            tall: mix(self.tall, to.tall),
        }
    }
}

impl Bar {
    fn new(what: What) -> Self {
        Self {
            what,
            failed: false,
            line: None,
            time: None,
            time_idle: None,
            cost: None,
        }
    }

    #[must_use]
    pub fn place(&self, m: Mode) -> Place {
        let span = match (m.view, m.idle) {
            (View::Line, _) => self.line,
            (View::Time, false) => self.time,
            (View::Time, true) => self.time_idle,
            (View::Cost, _) => self.cost,
        };
        let wait = matches!(self.what, What::Life | What::Stretch(Some(Kind::Idle), _));
        // A bar with no place in this view shrinks where it would have stood.
        let (left, width) = span.unwrap_or_else(|| {
            let at = self.time.or(self.time_idle).or(self.line);
            (at.map_or(0.0, |s| s.0), 0.0)
        });
        Place {
            left,
            width,
            alpha: if span.is_some() { 1.0 } else { 0.0 },
            tall: if wait && (m.view == View::Line || span.is_none()) {
                0.0
            } else {
                1.0
            },
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    /// Index into the report's `runs`; `None` is the tree's plan checks, which have no run.
    pub run: Option<usize>,
    pub title: String,
    pub depth: usize,
    pub live: bool,
    pub bars: Vec<Bar>,
    pub active_ms: u64,
    pub idle_ms: u64,
}

/// What the run did for its task. An eval runs the task many times under one title, so its runs
/// also say whose they are: `评测 #1 opus 执行`.
#[must_use]
pub fn part_of(run: &Run, variant: Option<u32>) -> String {
    let role = role_name(&run.role);
    match variant {
        Some(n) if run.role == "worker" => {
            tf!("评测 #{n} {} {role}", "Eval #{n} {} {role}", run_model(run))
        }
        Some(n) => tf!("评测 #{n} {role}", "Eval #{n} {role}"),
        None => role.to_owned(),
    }
}

impl Item {
    #[must_use]
    pub fn ms(&self, m: Mode) -> u64 {
        let idle = m.idle && m.view == View::Time;
        self.active_ms + if idle { self.idle_ms } else { 0 }
    }

    /// The bar at `x` (0..=1) in a row `px` pixels wide. Slivers are drawn 2 px wide and can be
    /// pointed at from a little beside them; the last bar drawn wins, as on screen.
    #[must_use]
    pub fn hit(&self, m: Mode, x: f64, px: f64) -> Option<usize> {
        let slack = 1.5 / px.max(1.0);
        // Where one stretch ends the next begins: that point is the next one's.
        let on = |p: Place| x >= p.left && x < p.left + p.width;
        let beside = |p: Place| x >= p.left - slack && x <= p.left + p.width + slack;
        let last = |over: &dyn Fn(Place) -> bool| {
            self.bars.iter().rposition(|b| {
                let p = b.place(m);
                p.alpha > 0.0 && over(p)
            })
        };
        let life = |i: usize| self.bars.get(i).is_some_and(|b| b.what == What::Life);
        match last(&on) {
            Some(i) if !life(i) => Some(i),
            exact => last(&beside).or(exact),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct List {
    pub items: Vec<Item>,
    /// The bar over the list: the whole subtree, by kind of time or by what the money went on.
    pub total: Vec<Bar>,
    /// The first start and the last end, in epoch milliseconds.
    pub from_ms: i64,
    pub to_ms: i64,
}

#[allow(clippy::cast_precision_loss)]
fn share(part: u64, whole: u64) -> f64 {
    part as f64 / whole.max(1) as f64
}

/// Which kind owns an instant that several stretches cover, lowest first: the daemon's order
/// (`SegmentKind`), so a row adds up to the run's totals.
fn rank(kind: Option<Kind>) -> u8 {
    match kind {
        Some(Kind::WaitPerson) => 0,
        Some(Kind::Llm) => 1,
        Some(Kind::Subagent) => 2,
        Some(Kind::Tool) => 3,
        Some(Kind::Captain) => 4,
        Some(Kind::Idle) => 5,
        None => 6,
    }
}

/// The time each stretch owns. Steps that ran side by side share their time instead of counting
/// it twice (Mac mini 12/23: a row said 3m27s for a run of 1m59s).
fn owned_ms(run: &Run) -> Vec<u64> {
    let mut edges = Vec::new();
    for (i, s) in run.segments.iter().enumerate() {
        if let (Some(a), Some(b)) = (epoch_ms(&s.start), epoch_ms(&s.end))
            && b > a
        {
            let key = (rank(Kind::parse(&s.kind)), i);
            edges.extend([(a, true, key), (b, false, key)]);
        }
    }
    edges.sort_unstable();
    let mut own = vec![0; run.segments.len()];
    let mut open = BTreeSet::new();
    let mut last = 0;
    for (at, starts, key) in edges {
        if let Some((_, i)) = open.first()
            && let Some(ms) = own.get_mut(*i)
        {
            *ms += u64::try_from(at - last).unwrap_or(0);
        }
        last = at;
        if starts {
            open.insert(key);
        } else {
            open.remove(&key);
        }
    }
    own
}

/// The stretches of a run in order, each where it is on the axis and pushed against the last.
fn stretches(run: &Run, lane: &Lane, longest: u64, longest_idle: u64) -> Vec<Bar> {
    let placed: HashMap<usize, Span> = lane
        .bars
        .iter()
        .map(|x| (x.segment, (x.from, x.to - x.from)))
        .collect();
    let mut life = Bar::new(What::Life);
    life.line = Some((lane.from, lane.to - lane.from));
    let mut out = vec![life];
    let own = owned_ms(run);
    let (active, whole) = lengths(run);
    // Steps the daemon merged cover their gaps too: the bars still add up to the run's figure.
    let parts = |idle: bool| -> u64 {
        let of = run.segments.iter().zip(&own);
        of.filter(|(s, _)| (s.kind == "idle") == idle)
            .map(|x| x.1)
            .sum()
    };
    let (fit, fit_idle) = (
        share(active, parts(false)),
        share(whole - active, parts(true)),
    );
    let (mut at, mut at_idle) = (0.0, 0.0);
    for (i, (s, ms)) in run.segments.iter().zip(&own).enumerate() {
        let kind = Kind::parse(&s.kind);
        let idle = kind == Some(Kind::Idle);
        let fit = if idle { fit_idle } else { fit };
        let (width, width_idle) = (share(*ms, longest) * fit, share(*ms, longest_idle) * fit);
        let mut b = Bar::new(What::Stretch(kind, i));
        b.failed = s.ok == Some(false);
        b.line = placed.get(&i).copied();
        // A step that ran wholly beside others adds no time.
        if *ms > 0 {
            if !idle {
                b.time = Some((at, width));
                at += width;
            }
            b.time_idle = Some((at_idle, width_idle));
            at_idle += width_idle;
        }
        out.push(b);
    }
    // Drawn last = on top: a wait over the tool that asks. The rest stays in order, so a short
    // command shows on the model's turn it ran in.
    out.sort_by_key(|b| matches!(b.what, What::Stretch(Some(Kind::WaitPerson), _)));
    if run.segments.is_empty() {
        out.extend(sums(&run.totals, longest, longest_idle));
    }
    out
}

fn sums(t: &Totals, longest: u64, longest_idle: u64) -> Vec<Bar> {
    let (mut at, mut at_idle) = (0u64, 0u64);
    Kind::ALL
        .into_iter()
        .zip(t.by_kind())
        .filter(|(_, ms)| *ms > 0)
        .map(|(kind, ms)| {
            let mut b = Bar::new(What::Sum(kind, ms));
            if kind != Kind::Idle {
                b.time = Some((share(at, longest), share(ms, longest)));
                at += ms;
            }
            b.time_idle = Some((share(at_idle, longest_idle), share(ms, longest_idle)));
            at_idle += ms;
            b
        })
        .collect()
}

fn money(parts: &[(Part, f64)], dearest: f64) -> Vec<Bar> {
    let mut at = 0.0;
    parts
        .iter()
        .map(|(part, usd)| {
            let mut b = Bar::new(What::Money(*part, *usd));
            let w = if dearest > 0.0 { usd / dearest } else { 0.0 };
            b.cost = Some((at, w));
            at += w;
            b
        })
        .collect()
}

/// How long a run took, without and with idle: the daemon's own totals.
fn lengths(x: &Run) -> (u64, u64) {
    (active_ms(&x.totals), x.totals.agent_ms())
}

fn total(r: &Report) -> Vec<Bar> {
    let Some(root) = r.root() else {
        return Vec::new();
    };
    let t = &root.subtree;
    let mut out = sums(t, active_ms(t), t.agent_ms());
    // The timeline has the same total over it as 时长 without idle.
    for b in &mut out {
        b.line = b.time;
    }
    let parts: Vec<(Part, f64)> = breakdown(r).iter().map(|s| (s.part, s.usd)).collect();
    out.extend(money(&parts, parts.iter().map(|p| p.1).sum()));
    out
}

/// One entry under the total bar: what, and `1m00s · 50%`.
#[must_use]
pub fn legend(l: &List, m: Mode) -> Vec<(What, &'static str, String)> {
    let shown = |b: &&Bar| b.place(m).alpha > 0.0;
    let (ms, usd) = l
        .total
        .iter()
        .filter(shown)
        .fold((0, 0.0), |(ms, usd), b| match b.what {
            What::Sum(_, x) => (ms + x, usd),
            What::Money(_, x) => (ms, usd + x),
            _ => (ms, usd),
        });
    l.total
        .iter()
        .filter(shown)
        .filter_map(|b| match b.what {
            What::Sum(k, x) => Some((
                b.what,
                kind_phrase(Some(k)),
                format!("{} · {}%", dur(x), pct(x, ms)),
            )),
            What::Money(p, x) => Some((
                b.what,
                Part::name(p),
                format!("{} · {}", small_money(x), super::costs::pct(x / usd)),
            )),
            _ => None,
        })
        .collect()
}

/// The rows: runs in tree order, then the plan checks. `now_ms` ends a live run's line.
#[must_use]
pub fn build(r: &Report, now_ms: i64) -> List {
    let line = layout(r, now_ms);
    let checks = r.planning.as_ref().filter(|p| p.cost_usd > 0.0);
    let all: Vec<(u64, u64)> = r
        .runs
        .iter()
        .map(lengths)
        .chain(checks.map(|p| (active_ms(p), p.agent_ms())))
        .collect();
    let longest = all.iter().map(|x| x.0).max().unwrap_or(0);
    let longest_idle = all.iter().map(|x| x.1).max().unwrap_or(0);
    let dearest = r
        .runs
        .iter()
        .map(|x| x.totals.cost_usd)
        .chain(checks.map(|p| p.cost_usd))
        .fold(0.0, f64::max);
    let mut items: Vec<Item> = line
        .lanes
        .iter()
        .filter_map(|lane| {
            let i = r.runs.iter().position(|x| x.run_id == lane.run_id)?;
            let run = r.runs.get(i)?;
            let (active, whole) = lengths(run);
            let mut bars = stretches(run, lane, longest, longest_idle);
            bars.extend(money(&run_parts(run), dearest));
            Some(Item {
                run: Some(i),
                title: lane.task_title.clone(),
                depth: lane.depth,
                live: lane.live,
                bars,
                active_ms: active,
                idle_ms: whole - active,
            })
        })
        .collect();
    if let Some(p) = checks {
        let mut bars = sums(p, longest, longest_idle);
        bars.extend(money(&[(Part::PlanCheck, p.cost_usd)], dearest));
        items.push(Item {
            run: None,
            title: String::new(),
            depth: 0,
            live: false,
            bars,
            active_ms: active_ms(p),
            idle_ms: p.idle_ms,
        });
    }
    List {
        items,
        total: total(r),
        from_ms: line.start_ms,
        to_ms: line.start_ms + i64::try_from(line.span_ms).unwrap_or(0),
    }
}
