//! Short figures for durations, counts, money and timestamps (the same forms the TUI prints).

use super::model::Tokens;

/// `1h02m`, `3m05s`, `12s`, `0.4s`.
#[must_use]
pub fn dur(ms: u64) -> String {
    let s = ms / 1000;
    if ms < 1000 {
        format!("0.{}s", ms / 100)
    } else if s < 60 {
        format!("{s}s")
    } else if s < 3600 {
        format!("{}m{:02}s", s / 60, s % 60)
    } else {
        format!("{}h{:02}m", s / 3600, (s % 3600) / 60)
    }
}

/// `850`, `12.3k`, `123k`, `1.2M`.
#[must_use]
pub fn count(n: u64) -> String {
    #[allow(clippy::cast_precision_loss)]
    let f = n as f64;
    if n < 1000 {
        n.to_string()
    } else if n < 100_000 {
        format!("{:.1}k", f / 1000.0)
    } else if n < 1_000_000 {
        format!("{:.0}k", f / 1000.0)
    } else {
        format!("{:.1}M", f / 1_000_000.0)
    }
}

/// `$0.42`, `<$0.01`; `~` when it is an estimate.
#[must_use]
pub fn money(usd: f64, estimate: bool) -> String {
    let t = if usd <= 0.0 {
        "$0".to_owned()
    } else if usd < 0.005 {
        "<$0.01".to_owned()
    } else {
        format!("${usd:.2}")
    };
    if estimate && usd > 0.0 {
        format!("~{t}")
    } else {
        t
    }
}

/// A share of a run's cost, which can be a fraction of a cent: `~$0.004`, `~<$0.001`.
#[must_use]
pub fn small_money(usd: f64) -> String {
    if usd <= 0.0 {
        "$0".to_owned()
    } else if usd < 0.0005 {
        "~<$0.001".to_owned()
    } else if usd < 0.01 {
        format!("~${usd:.3}")
    } else {
        format!("~${usd:.2}")
    }
}

/// Read → written tokens as one short figure; empty when the model was not called.
#[must_use]
pub fn tokens(t: &Tokens) -> String {
    if t.read() == 0 && t.output == 0 {
        return String::new();
    }
    format!("{}→{}", count(t.read()), count(t.output))
}

/// Rounded percentage of `part` in `whole`; 0 when there is no whole.
#[must_use]
pub fn pct(part: u64, whole: u64) -> u64 {
    (part * 100 + whole / 2).checked_div(whole).unwrap_or(0)
}

/// Milliseconds since the epoch for `2026-12-19T07:39:27.123Z` (the protocol's only form).
#[must_use]
pub fn epoch_ms(ts: &str) -> Option<i64> {
    if ts.len() < 20 || !ts.ends_with('Z') {
        return None;
    }
    let num = |r: std::ops::Range<usize>| -> Option<i64> { ts.get(r)?.parse().ok() };
    let (year, month, day) = (num(0..4)?, num(5..7)?, num(8..10)?);
    let (hour, min, sec) = (num(11..13)?, num(14..16)?, num(17..19)?);
    let frac = ts.get(19..ts.len() - 1).unwrap_or("");
    let ms = match frac.strip_prefix('.') {
        Some(f) if !f.is_empty() => {
            let digits: String = f.chars().chain("000".chars()).take(3).collect();
            digits.parse::<i64>().ok()?
        }
        _ => 0,
    };
    // Days from civil (Howard Hinnant).
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let yoe = year - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(((days * 24 + hour) * 60 + min) * 60_000 + sec * 1000 + ms)
}

/// `+mm:ss`, or `+h:mm:ss`, for an offset in milliseconds.
#[must_use]
pub fn offset(ms: i64) -> String {
    let s = ms.max(0) / 1000;
    if s >= 3600 {
        format!("+{}:{:02}:{:02}", s / 3600, (s % 3600) / 60, s % 60)
    } else {
        format!("+{:02}:{:02}", s / 60, s % 60)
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
