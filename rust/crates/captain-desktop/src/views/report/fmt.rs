//! `captain-client`'s short figures, and the ones only the app shows.

pub use captain_client::report::figures::{count, dur, epoch_ms, money, pct, tokens};

/// A share of a run's cost, which can be a fraction of a cent: `~$0.004`, `<$0.001`.
#[must_use]
pub fn small_money(usd: f64) -> String {
    if usd <= 0.0 {
        "$0".to_owned()
    } else if usd < 0.0005 {
        "<$0.001".to_owned()
    } else if usd < 0.01 {
        format!("~${usd:.3}")
    } else {
        format!("~${usd:.2}")
    }
}
