//! Numbers for the G0 performance check: key-to-echo latency and paint time per pane, kept as
//! samples and summarised as percentiles (written to `CAPTAIN_DESKTOP_PERF` and shown in the HUD).

use std::time::Duration;

#[derive(Debug, Default, Clone)]
pub struct Samples {
    values: Vec<f64>,
}

/// Enough for minutes of typing; older samples drop off.
const KEEP: usize = 4096;

impl Samples {
    pub fn push(&mut self, d: Duration) {
        if self.values.len() == KEEP {
            self.values.remove(0);
        }
        self.values.push(d.as_secs_f64() * 1000.0);
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.values.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    /// The `p`th percentile in milliseconds (nearest rank), `None` with no samples.
    #[must_use]
    pub fn percentile(&self, p: f64) -> Option<f64> {
        if self.values.is_empty() {
            return None;
        }
        let mut v = self.values.clone();
        v.sort_by(f64::total_cmp);
        #[allow(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            clippy::cast_precision_loss
        )]
        let rank = ((p / 100.0) * v.len() as f64).ceil().max(1.0) as usize;
        v.get(rank.min(v.len()) - 1).copied()
    }

    /// `p50/p95/max` in ms, for logs and the HUD.
    #[must_use]
    pub fn summary(&self) -> String {
        match (
            self.percentile(50.0),
            self.percentile(95.0),
            self.percentile(100.0),
        ) {
            (Some(a), Some(b), Some(c)) => format!("{a:.1}/{b:.1}/{c:.1}ms n={}", self.len()),
            _ => "-".to_owned(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percentiles_by_nearest_rank() {
        let mut s = Samples::default();
        assert_eq!(s.percentile(50.0), None);
        for ms in 1..=100 {
            s.push(Duration::from_millis(ms));
        }
        assert_eq!(s.percentile(50.0), Some(50.0));
        assert_eq!(s.percentile(95.0), Some(95.0));
        assert_eq!(s.percentile(100.0), Some(100.0));
        assert!(s.summary().starts_with("50.0/95.0/100.0ms"));
    }
}
