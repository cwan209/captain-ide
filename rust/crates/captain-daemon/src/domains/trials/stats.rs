//! `trial.stats` (§21.5): finished variants grouped by model × effort × task size. A person's own
//! history is small and tasks differ a lot, so every group carries its sample count and groups
//! under [`LOW_SAMPLE`] are flagged for the UI to grey out: these numbers are a hint, not a result.

use std::collections::BTreeMap;

use serde::Serialize;

/// Fewer samples than this and a group is marked `lowSample`.
pub const LOW_SAMPLE: usize = 5;

/// One finished variant, as the stats need it.
#[derive(Debug, Clone, PartialEq)]
pub struct Sample {
    pub model: String,
    pub effort: Option<String>,
    pub size: Option<String>,
    /// Commands passed and the verifier said pass.
    pub passed: bool,
    pub cost_usd: Option<f64>,
    pub duration_sec: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Group {
    pub model: String,
    pub effort: Option<String>,
    pub size: Option<String>,
    pub samples: usize,
    pub pass_rate: f64,
    /// `None` when no sample of the group reported it.
    pub avg_cost_usd: Option<f64>,
    pub avg_duration_sec: Option<f64>,
    pub low_sample: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Stats {
    pub groups: Vec<Group>,
}

/// Round to a few places: the stats are read by agents, whose comparisons
/// should not hinge on float noise.
fn round(x: f64, places: i32) -> f64 {
    let f = 10f64.powi(places);
    (x * f).round() / f
}

#[allow(clippy::cast_precision_loss)]
fn mean(xs: impl Iterator<Item = Option<f64>>) -> Option<f64> {
    let v: Vec<f64> = xs.flatten().collect();
    (!v.is_empty()).then(|| v.iter().sum::<f64>() / v.len() as f64)
}

#[allow(clippy::cast_precision_loss)]
#[must_use]
pub fn aggregate(samples: &[Sample]) -> Stats {
    type Key = (String, Option<String>, Option<String>);
    let mut by: BTreeMap<Key, Vec<&Sample>> = BTreeMap::new();
    for s in samples {
        by.entry((s.model.clone(), s.effort.clone(), s.size.clone()))
            .or_default()
            .push(s);
    }
    let mut groups: Vec<Group> = by
        .into_iter()
        .map(|((model, effort, size), v)| {
            let n = v.len() as f64;
            let passed = v.iter().filter(|s| s.passed).count() as f64;
            Group {
                model,
                effort,
                size,
                samples: v.len(),
                pass_rate: round(passed / n, 3),
                avg_cost_usd: mean(v.iter().map(|s| s.cost_usd)).map(|x| round(x, 4)),
                avg_duration_sec: mean(v.iter().map(|s| s.duration_sec)).map(|x| round(x, 1)),
                low_sample: v.len() < LOW_SAMPLE,
            }
        })
        .collect();
    // The groups worth reading first: most samples, then the best pass rate.
    groups.sort_by(|a, b| {
        b.samples
            .cmp(&a.samples)
            .then(b.pass_rate.total_cmp(&a.pass_rate))
            .then(a.model.cmp(&b.model))
            .then(a.effort.cmp(&b.effort))
            .then(a.size.cmp(&b.size))
    });
    Stats { groups }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(model: &str, effort: &str, size: &str, passed: bool, cost: f64) -> Sample {
        Sample {
            model: model.into(),
            effort: Some(effort.into()),
            size: Some(size.into()),
            passed,
            cost_usd: Some(cost),
            duration_sec: Some(60.0),
        }
    }

    #[test]
    fn groups_by_model_effort_and_size() {
        let mut v: Vec<Sample> = (0..5)
            .map(|i| s("sonnet", "medium", "M", i < 4, 1.0))
            .collect();
        v.push(s("opus", "high", "M", true, 3.0));
        v.push(s("opus", "high", "M", false, 2.0));
        v.push(s("opus", "high", "S", true, 1.0));
        let st = aggregate(&v);
        assert_eq!(st.groups.len(), 3);
        let g = &st.groups[0];
        assert_eq!((g.model.as_str(), g.samples), ("sonnet", 5));
        assert!((g.pass_rate - 0.8).abs() < 1e-9);
        assert!(!g.low_sample);
        let o = &st.groups[1];
        assert_eq!((o.model.as_str(), o.size.as_deref()), ("opus", Some("M")));
        assert_eq!(o.avg_cost_usd, Some(2.5));
        assert!(o.low_sample);
        assert!(aggregate(&[]).groups.is_empty());
    }
}
