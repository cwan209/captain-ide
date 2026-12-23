//! What a run spent that was cut before Claude said so. A headless run learns its cost only when
//! its turn ends, so one stopped by a restart counted as free (exploratory P26, 12/22). Its session
//! log has the tokens of every reply; at list prices they come close to the bill.

use captain_core::Run;

use super::Report;
use super::model::{Tokens, read_ratio};

/// Dollars per million plain input tokens (Anthropic's price list, 12/2026), the rest follows from
/// the ratios in [`Tokens::weight`]. A bare alias is the newest of its family. `None` for a model
/// nobody here knows the price of.
fn input_price(model: &str, prompt: u64) -> Option<f64> {
    let m = model.to_ascii_lowercase();
    let has = |s: &str| m.contains(s);
    Some(if has("fable") || has("mythos") {
        if has("-5-1") || m.ends_with("-5") {
            10.0
        } else {
            8.0
        }
    } else if has("opus") {
        if has("opus-4") || m.ends_with("-5") {
            5.0
        } else {
            4.0
        }
    } else if has("sonnet") {
        if has("sonnet-4") { 3.0 } else { 2.0 }
    } else if has("haiku-4") {
        1.0
    } else if has("haiku") {
        // The one model with a dearer rate for long prompts.
        if prompt > 100_000 { 0.5 } else { 0.1 }
    } else {
        return None;
    })
}

fn usd(model: &str, replies: impl Iterator<Item = Tokens>) -> Option<f64> {
    let read = read_ratio(model);
    let mut sum = 0.0;
    for t in replies {
        sum += t.weight(read) * input_price(model, t.total_in())? / 1e6;
    }
    (sum > 0.0).then_some(sum)
}

impl Report {
    /// Model calls in the run's session so far; 0 without a log.
    #[must_use]
    pub fn replies(&self, run: &Run) -> i64 {
        let n = self.steps_of(run).map_or(0, |s| s.len());
        i64::try_from(n).unwrap_or(0)
    }

    /// An estimate from the run's session log; `None` when there is no log or no known price.
    #[must_use]
    pub fn unbilled(&self, run: &Run) -> Option<f64> {
        let steps = self.steps_of(run)?;
        usd(
            &run.model,
            steps.iter().filter_map(|s| s.tokens).map(Tokens::from),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reply(cache_read: u64) -> Tokens {
        Tokens {
            input: 1_000,
            output: 2_000,
            cache_read,
            cache_write: 10_000,
            cache_write_1h: 10_000,
        }
    }

    #[test]
    fn list_prices_per_reply() {
        let close = |a: Option<f64>, b: f64| assert!((a.unwrap() - b).abs() < 1e-9, "{a:?} {b}");
        // 1k input, 2k output at 5x, 10k one-hour writes at 2x, 80k reads at 0.05x: 35k at $2.
        close(usd("sonnet", [reply(80_000)].into_iter()), 0.07);
        close(usd("claude-opus-5-6", [reply(80_000)].into_iter()), 0.14);
        close(usd("claude-opus-5", [reply(80_000)].into_iter()), 0.175);
        // Each reply is priced by its own prompt: 39k at $0.10, then 51k at $0.50.
        let two = [reply(80_000), reply(200_000)];
        close(usd("haiku", two.into_iter()), 0.0039 + 0.0255);
        assert_eq!(usd("gpt", [reply(0)].into_iter()), None);
        assert_eq!(usd("sonnet", std::iter::empty()), None);
    }
}
