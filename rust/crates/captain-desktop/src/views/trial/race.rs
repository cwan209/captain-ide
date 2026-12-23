//! The race while an eval runs: which stage each version is at, and how its cost and time compare
//! with the others'. The daemon knows no percentage of a task done, so none is shown: a version is
//! at work, being checked, or has its result. Platform-free.

use serde::Deserialize;
use serde_json::Value;

use super::labels::verifying;
use super::model::{TrialView, Variant, parse};
use super::waits::{self, Wait};
use crate::store::model::unix_seconds;

/// Time scales the bars are measured on while the race is open, in seconds. A step at a time, or
/// every bar would shrink a little every second.
const SCALES: [f64; 10] = [
    60.0, 120.0, 300.0, 600.0, 900.0, 1800.0, 3600.0, 7200.0, 14400.0, 28800.0,
];
/// A bar redraws the window as it grows: it does so at most this often on its way.
const STEPS: f64 = 40.0;

/// A row of `run.list`: when a worker began, whose it was and what it cost.
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct RunTimes {
    pub id: String,
    pub started_at: Option<String>,
    pub role: String,
    /// The eval it ran in, as a version or its check.
    pub trial_id: Option<String>,
    pub cost_usd: Option<f64>,
}

#[must_use]
pub fn runs(v: &Value) -> Vec<RunTimes> {
    v.get("items")
        .and_then(|i| parse::<Vec<RunTimes>>(i).ok())
        .unwrap_or_default()
}

/// What the task's own work cost: its workers outside any eval, and the picked version when the
/// work came from one. The task's own figure counts every eval as well (Mac mini 12/23: $0.44 on
/// a change that cost $0.005). None when nobody counted it.
#[must_use]
pub fn own_cost(runs: &[RunTimes], picked: Option<&str>) -> Option<f64> {
    let own = runs
        .iter()
        .filter(|r| Some(r.id.as_str()) == picked || (r.role == "worker" && r.trial_id.is_none()));
    let costs: Vec<f64> = own.filter_map(|r| r.cost_usd).collect();
    Some(costs.iter().sum::<f64>()).filter(|c| *c > 0.0)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    /// Its worker has not begun.
    Waiting,
    Working,
    /// Its worker asked the person something and waits.
    Asking,
    Checking,
    Passed,
    /// Checked and short of the done-when, or it broke before it got that far.
    Short,
    Stopped,
}

impl Stage {
    #[must_use]
    pub fn live(self) -> bool {
        matches!(
            self,
            Self::Waiting | Self::Working | Self::Asking | Self::Checking
        )
    }
}

/// One version in the race.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Lane {
    pub stage: Stage,
    /// The worker's time so far, or in all, without its waits for the person.
    pub seconds: Option<f64>,
    /// How long it waited for the person's answers.
    pub waited: i64,
    /// How long its bars are, 0 to 1.
    pub cost: f32,
    pub time: f32,
}

fn stage(v: &Variant, started: bool, asks: bool, open: bool) -> Stage {
    let passed = || {
        let verdict = v.verify.as_ref().and_then(|x| x.verdict.as_deref());
        v.outcome == "finished" && verdict == Some("pass")
    };
    match v.outcome.as_str() {
        "stopped" => Stage::Stopped,
        // An eval that ended has nobody at work, whatever its rows still say.
        "asked" if open => Stage::Asking,
        // The commands ran, or the worker's time is in: only the verdict is missing.
        // The daemon says `asked` once the worker's turn is over; one that waits inside its turn
        // for the answer (`capi wait`) is still `running` there (Mac mini 12/23).
        "running" if open && asks => Stage::Asking,
        "running" if verifying(v) || v.verify.is_some() => Stage::Checking,
        "running" if started => Stage::Working,
        "running" => Stage::Waiting,
        _ if passed() => Stage::Passed,
        _ => Stage::Short,
    }
}

#[allow(clippy::cast_possible_truncation)]
fn part(x: f64, of: f64) -> f32 {
    if of <= 0.0 || x <= 0.0 {
        return 0.0;
    }
    ((x / of).min(1.0) * STEPS).ceil() as f32 / STEPS as f32
}

/// Every version's lane, in the trial's order. `now` is in Unix seconds; `own_cost` is what the
/// task's own work cost, so the bars compare with #0 too; `asking` are the runs with a question
/// open to the person.
#[must_use]
pub fn lanes(
    t: &TrialView,
    runs: &[RunTimes],
    asking: &[String],
    waits: &[Wait],
    own_cost: Option<f64>,
    now: i64,
) -> Vec<Lane> {
    let open = t.state == "running";
    let began = |v: &Variant| {
        let run = runs.iter().find(|r| Some(&r.id) == v.run.as_ref())?;
        unix_seconds(run.started_at.as_deref()?)
    };
    #[allow(clippy::cast_precision_loss)]
    let so_far = |v: &Variant| began(v).map(|at| (now - at).max(0) as f64);
    let waited = |v: &Variant| waits::waited(waits, v.run.as_deref(), now);
    #[allow(clippy::cast_precision_loss)]
    let seconds = |v: &Variant| {
        let all = match v.duration_sec {
            // No clock runs in an eval that ended.
            None if open => so_far(v),
            known => known,
        };
        all.map(|s| (s - waited(v) as f64).max(0.0))
    };
    let asks = |v: &Variant| v.run.as_ref().is_some_and(|r| asking.contains(r));
    let longest = t.variants.iter().filter_map(seconds).fold(0.0, f64::max);
    let scale = if open {
        SCALES
            .into_iter()
            .find(|s| *s >= longest)
            .unwrap_or(longest)
    } else {
        longest
    };
    let dearest = most_spent(t, own_cost);
    t.variants
        .iter()
        .map(|v| Lane {
            stage: stage(v, began(v).is_some(), asks(v), open),
            seconds: seconds(v),
            waited: waited(v),
            cost: part(v.cost_usd.unwrap_or(0.0), dearest),
            time: part(seconds(v).unwrap_or(0.0), scale),
        })
        .collect()
}

fn most_spent(t: &TrialView, own_cost: Option<f64>) -> f64 {
    let costs = t.variants.iter().filter_map(|v| v.cost_usd);
    costs.chain(own_cost).fold(0.0, f64::max)
}

/// #0's cost bar on the versions' scale.
#[must_use]
pub fn own_part(t: &TrialView, own_cost: f64) -> f32 {
    part(own_cost, most_spent(t, Some(own_cost)))
}

/// `6:05`, `1:02:09`: a clock that runs, where a finished time reads `6m05s`.
#[must_use]
pub fn clock(seconds: f64) -> String {
    #[allow(clippy::cast_possible_truncation)]
    let s = seconds.max(0.0) as i64;
    let (h, m, s) = (s / 3600, s / 60 % 60, s % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

/// The done-when to list on a card: only when the check counted exactly these, since the text may
/// have changed after the eval began.
#[must_use]
pub fn criteria(acceptance: &str, total: Option<u32>) -> Vec<String> {
    let lines: Vec<String> = crate::views::plan::table::rows::lines(acceptance)
        .into_iter()
        .map(|l| l.text)
        .collect();
    let same = total.is_none_or(|t| usize::try_from(t).is_ok_and(|t| t == lines.len()));
    if same { lines } else { Vec::new() }
}
