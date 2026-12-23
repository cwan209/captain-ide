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

/// `09:41` on the person's clock, for a time in epoch milliseconds.
#[must_use]
pub fn clock(ms: i64) -> String {
    clock_in(ms, jiff::tz::TimeZone::system())
}

#[must_use]
pub fn clock_in(ms: i64, tz: jiff::tz::TimeZone) -> String {
    jiff::Timestamp::from_millisecond(ms).map_or_else(
        |_| String::new(),
        |t| t.to_zoned_datetime(tz).strftime("%H:%M").to_string(),
    )
}

/// When a stretch began, on the person's clock.
#[must_use]
pub fn began(ts: &str) -> String {
    epoch_ms(ts).map(clock).unwrap_or_default()
}
