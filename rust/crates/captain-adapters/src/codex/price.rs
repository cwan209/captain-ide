//! What a request to a Codex model costs. Codex names no price, and a plan of theirs bills none: this
//! is what the same tokens cost through the API, so that a task's cost can be compared.

use serde_json::Value;

/// Dollars per million plain input tokens (the API's price list, 12/2026). For all of these a cache
/// read costs 0.05 of it, a cache write 1.25, and output 5 times as much.
const INPUT: [(&str, f64); 3] = [
    ("gpt-6.3-astra", 8.0),
    ("gpt-6.2-sol", 2.0),
    ("gpt-6.1-terra", 1.0),
];
/// The one with a dearer cache read.
const LUNA: (&str, f64, f64) = ("gpt-6-luna", 0.10, 0.10);

/// A prompt longer than this doubles the price of input, and output costs half as much again.
const LONG: u64 = 272_000;

/// The cost in dollars of one request's `token_usage`; `None` for a model without a known price.
pub(super) fn usd(model: &str, usage: &Value) -> Option<f64> {
    let (price, read) = if model == LUNA.0 {
        (LUNA.1, LUNA.2)
    } else {
        (INPUT.iter().find(|(m, _)| *m == model)?.1, 0.05)
    };
    let count = |key: &str| usage[key].as_u64().unwrap_or(0);
    let all = usage["input_tokens"].as_u64()?;
    let (cached, written) = (
        count("cached_input_tokens"),
        count("cache_write_input_tokens"),
    );
    let plain = all.saturating_sub(cached + written);
    let (more_in, more_out) = if all > LONG { (2.0, 1.5) } else { (1.0, 1.0) };
    #[allow(clippy::cast_precision_loss)]
    let [plain, cached, written, output] =
        [plain, cached, written, count("output_tokens")].map(|n| n as f64);
    let input = (plain + cached * read + written * 1.25) * more_in;
    Some((input + output * 5.0 * more_out) * price / 1e6)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use serde_json::json;

    #[test]
    fn a_request_costs_what_the_price_list_says() {
        let usage = json!({
            "input_tokens": 200_000,
            "cached_input_tokens": 90_000,
            "cache_write_input_tokens": 10_000,
            "output_tokens": 10_000,
        });
        // 100k at $2, 90k at $0.10, 10k at $2.50 and 10k at $10.
        let cost = usd("gpt-6.2-sol", &usage).unwrap();
        assert!((cost - 0.334).abs() < 1e-9, "{cost}");
        assert_eq!(usd("gpt-9", &usage), None);
        // 300k at $4 and 10k at $15.
        let long = json!({ "input_tokens": 300_000, "output_tokens": 10_000 });
        let cost = usd("gpt-6.2-sol", &long).unwrap();
        assert!((cost - 1.35).abs() < 1e-9, "{cost}");
    }
}
