//! The daemon's clock. Test builds move it forward (`system.clockAdvance`) so a black-box test sees
//! a 15-minute timeout in a second. Timers still fire on real time; whoever needs the moved clock
//! subscribes to [`Clock::advanced`] and re-checks.

use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use tokio::sync::watch;

#[derive(Debug, Clone)]
pub struct Clock {
    inner: Arc<Inner>,
}

#[derive(Debug)]
struct Inner {
    offset_ms: AtomicI64,
    advanced: watch::Sender<i64>,
    fixed_base_ms: Option<i64>,
}

impl Default for Clock {
    fn default() -> Self {
        Self::system()
    }
}

impl Clock {
    #[must_use]
    pub fn system() -> Self {
        Self::with_base(None)
    }

    /// A clock frozen at `base_ms` until advanced (unit tests).
    #[must_use]
    pub fn fixed(base_ms: i64) -> Self {
        Self::with_base(Some(base_ms))
    }

    fn with_base(fixed_base_ms: Option<i64>) -> Self {
        let (advanced, _) = watch::channel(0);
        Self {
            inner: Arc::new(Inner {
                offset_ms: AtomicI64::new(0),
                advanced,
                fixed_base_ms,
            }),
        }
    }

    #[must_use]
    pub fn now_ms(&self) -> i64 {
        let base = self.inner.fixed_base_ms.unwrap_or_else(|| {
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
        });
        base.saturating_add(self.inner.offset_ms.load(Ordering::SeqCst))
    }

    /// ISO 8601 UTC with milliseconds, as JS `toISOString()` writes it (events compare as text).
    #[must_use]
    pub fn now_iso(&self) -> String {
        iso_from_ms(self.now_ms())
    }

    /// Test builds only; the caller checks that.
    pub fn advance(&self, ms: i64) {
        let total = self.inner.offset_ms.fetch_add(ms, Ordering::SeqCst) + ms;
        self.inner.advanced.send_replace(total);
    }

    /// Changes each time the clock is advanced.
    #[must_use]
    pub fn advanced(&self) -> watch::Receiver<i64> {
        self.inner.advanced.subscribe()
    }
}

/// Milliseconds since the epoch → `YYYY-MM-DDTHH:MM:SS.mmmZ` (proleptic Gregorian, UTC).
#[must_use]
#[allow(clippy::many_single_char_names)]
pub fn iso_from_ms(ms: i64) -> String {
    let days = ms.div_euclid(86_400_000);
    let rem = ms.rem_euclid(86_400_000);
    let (h, m, s, milli) = (
        rem / 3_600_000,
        rem / 60_000 % 60,
        rem / 1000 % 60,
        rem % 1000,
    );
    // Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let mo = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(mo <= 2);
    format!("{y:04}-{mo:02}-{d:02}T{h:02}:{m:02}:{s:02}.{milli:03}Z")
}

/// `YYYY-MM-DDTHH:MM:SS[.fff]Z` → milliseconds since the epoch; `None` for anything else.
#[must_use]
#[allow(clippy::many_single_char_names)]
pub fn ms_from_iso(iso: &str) -> Option<i64> {
    let b = iso.as_bytes();
    if b.len() < 20
        || b[4] != b'-'
        || b[7] != b'-'
        || b[10] != b'T'
        || b[13] != b':'
        || b[16] != b':'
    {
        return None;
    }
    let num = |r: std::ops::Range<usize>| -> Option<i64> {
        let s = iso.get(r)?;
        s.bytes()
            .all(|c| c.is_ascii_digit())
            .then(|| s.parse().ok())?
    };
    let (y, mo, d) = (num(0..4)?, num(5..7)?, num(8..10)?);
    let (h, mi, s) = (num(11..13)?, num(14..16)?, num(17..19)?);
    let rest = iso.get(19..)?;
    let frac = rest.strip_suffix('Z')?;
    let milli = match frac.strip_prefix('.') {
        None if frac.is_empty() => 0,
        Some(f) if !f.is_empty() && f.bytes().all(|c| c.is_ascii_digit()) => {
            let f3: String = f.chars().chain("000".chars()).take(3).collect();
            f3.parse().ok()?
        }
        _ => return None,
    };
    if !(1..=12).contains(&mo) || !(1..=31).contains(&d) || h > 23 || mi > 59 || s > 60 {
        return None;
    }
    // Howard Hinnant's days_from_civil.
    let y = if mo <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = if mo > 2 { mo - 3 } else { mo + 9 };
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(days * 86_400_000 + h * 3_600_000 + mi * 60_000 + s * 1000 + milli)
}

/// "90s", "5m", "1.5h", "200ms" → milliseconds.
#[must_use]
pub fn parse_duration(text: &str) -> Option<i64> {
    let split = text.find(|c: char| !(c.is_ascii_digit() || c == '.'))?;
    let (num, unit) = text.split_at(split);
    let unit_ms = match unit {
        "ms" => 1.0,
        "s" => 1000.0,
        "m" => 60_000.0,
        "h" => 3_600_000.0,
        _ => return None,
    };
    if num.is_empty() || num.starts_with('.') || num.ends_with('.') || num.matches('.').count() > 1
    {
        return None;
    }
    let n: f64 = num.parse().ok()?;
    #[allow(clippy::cast_possible_truncation)]
    Some((n * unit_ms).round() as i64)
}

#[cfg(test)]
mod tests {
    #[test]
    fn iso_round_trips() {
        for ms in [0, 1_797_000_000_123, 951_782_400_000] {
            assert_eq!(super::ms_from_iso(&super::iso_from_ms(ms)), Some(ms));
        }
        assert_eq!(
            super::ms_from_iso("2026-12-18T08:00:00Z"),
            super::ms_from_iso("2026-12-18T08:00:00.000Z")
        );
        assert_eq!(super::ms_from_iso("2026-12-18 08:00:00Z"), None);
        assert_eq!(super::ms_from_iso("nope"), None);
    }

    use super::*;

    #[test]
    fn iso_matches_js() {
        assert_eq!(iso_from_ms(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(iso_from_ms(1_797_580_800_123), "2026-12-18T08:00:00.123Z");
        assert_eq!(iso_from_ms(951_782_400_000), "2000-02-29T00:00:00.000Z");
    }

    #[test]
    fn advance_moves_now_and_notifies() {
        let c = Clock::fixed(1000);
        let mut rx = c.advanced();
        c.advance(500);
        assert_eq!(c.now_ms(), 1500);
        assert!(rx.has_changed().unwrap());
        assert_eq!(*rx.borrow_and_update(), 500);
    }

    #[test]
    fn durations() {
        assert_eq!(parse_duration("90s"), Some(90_000));
        assert_eq!(parse_duration("1.5h"), Some(5_400_000));
        assert_eq!(parse_duration("200ms"), Some(200));
        assert_eq!(parse_duration("5"), None);
        assert_eq!(parse_duration("m"), None);
        assert_eq!(parse_duration("1.2.3s"), None);
    }
}
