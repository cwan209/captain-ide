//! What a request to a Gemini model costs. agy names no price, and a plan of Google's bills none:
//! this is what the same tokens cost through the API, so that a task's cost can be compared.

use super::log::Reply;

/// Dollars per million tokens of input, output and cache reads (the API's price list, 12/2026),
/// by how the model's name begins: agy puts the effort at its end.
const PRICES: [(&str, [f64; 3]); 8] = [
    ("gemini-helium", [1.5, 7.5, 0.075]),
    ("gemini-4-carbon", [4.0, 20.0, 0.20]),
    // Retired 12/15: Google answers with Carbon.
    ("gemini-4-argon", [4.0, 20.0, 0.20]),
    ("gemini-4-neon", [3.0, 15.0, 0.15]),
    ("gemini-4-hydrogen", [1.5, 7.5, 0.075]),
    // From 1/2027; half of it before.
    ("gemini-3.8-flash", [1.5, 7.5, 0.15]),
    ("gemini-3.6-flash", [1.5, 7.5, 0.15]),
    ("gemini-3.1-pro", [2.0, 12.0, 0.20]),
];

/// The one whose long prompts cost more, from how many tokens, and what then.
const PRO: (&str, u64, [f64; 3]) = ("gemini-3.1-pro", 200_000, [4.0, 18.0, 0.40]);

/// The cost of one reply in dollars; `None` for a model without a known price.
#[must_use]
pub fn usd(r: &Reply) -> Option<f64> {
    let is = |m: &str| r.model.starts_with(m);
    let mut price = PRICES.iter().find(|(m, _)| is(m))?.1;
    if is(PRO.0) && r.input + r.cached > PRO.1 {
        price = PRO.2;
    }
    #[allow(clippy::cast_precision_loss)]
    let tokens = [r.input, r.output, r.cached].map(|n| n as f64);
    let sum: f64 = tokens.iter().zip(price).map(|(n, p)| n * p).sum();
    Some(sum / 1e6)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn reply(model: &str, cached: u64) -> Reply {
        Reply {
            model: model.into(),
            input: 100_000,
            cached,
            output: 10_000,
        }
    }

    #[test]
    fn a_reply_costs_what_the_price_list_says() {
        let near = |r: &Reply, want: f64| {
            let got = usd(r).unwrap();
            assert!((got - want).abs() < 1e-9, "{got}");
        };
        // 100k at $3, 10k at $15 and 90k at $0.15.
        near(&reply("gemini-4-neon-high", 90_000), 0.4635);
        near(&reply("gemini-helium-high", 100_000), 0.2325);
        near(&reply("gemini-3.1-pro-low", 100_000), 0.34);
        near(&reply("gemini-3.1-pro-low", 100_001), 0.620_000_4);
        assert_eq!(usd(&reply("gemini-9", 0)), None);
    }
}
