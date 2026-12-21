//! What a session pays before it works, and what it pays again when its cache expires (1.34.0).
//! In the 12/21 benchmark most of a tree's cost was sessions writing their opening prompt to the
//! cache; the report shows that apart so it can be weighed against the work itself.

use std::collections::BTreeMap;

use captain_core::RunRole;

use super::build::Seg;
use super::model::{ReportRun, Rewarm, RoleCost, SegmentKind, Startup, Tokens, Totals};

/// A later call that writes fewer tokens than this is new context, not a cache gone cold.
const REWARM_MIN_TOKENS: u64 = 5_000;

/// The run's first model call, and the later calls that found the cache expired. Costs are the
/// run's exact cost shared by token price weight, as segment costs are.
#[must_use]
pub fn startup_of(
    segs: &[Seg],
    totals: &Totals,
    cost: Option<f64>,
    read: f64,
) -> (Option<Startup>, Option<Rewarm>) {
    let calls: Vec<Tokens> = segs
        .iter()
        .filter(|s| s.kind == SegmentKind::Llm)
        .filter_map(|s| s.tokens)
        .collect();
    let Some(first) = calls.first() else {
        return (None, None);
    };
    let whole = totals.tokens.weight(read);
    let share = |w: f64| {
        cost.filter(|_| whole > 0.0)
            .map(|c| round_usd(c * w / whole))
    };
    let prompt = Tokens {
        output: 0,
        ..*first
    };
    let startup = Startup {
        tokens: prompt,
        cost_usd: share(prompt.weight(read)),
        warm: first.cache_read > first.cache_write,
    };
    let mut re = (0u64, 0u64, 0.0f64);
    for pair in calls.windows(2) {
        let (prev, cur) = (&pair[0], &pair[1]);
        let before = prev.total_in() + prev.output;
        // The cache held less than half of what the session had already sent: it expired, and
        // the call wrote the context again.
        if cur.cache_write >= REWARM_MIN_TOKENS && cur.cache_read * 2 < before {
            let n = cur.cache_write.min(before);
            re.0 += 1;
            re.1 += n;
            re.2 += Tokens {
                cache_write: n,
                cache_write_1h: n.min(cur.cache_write_1h),
                ..Tokens::default()
            }
            .weight(read);
        }
    }
    let rewarm = (re.0 > 0).then(|| Rewarm {
        calls: re.0,
        tokens: re.1,
        cost_usd: share(re.2),
    });
    (Some(startup), rewarm)
}

/// Cost by role across the tree, plan checks apart, largest first.
#[must_use]
pub fn by_role(runs: &[ReportRun], plan_checks: &[ReportRun]) -> Vec<RoleCost> {
    let mut groups: BTreeMap<(bool, String), RoleCost> = BTreeMap::new();
    let tagged = runs
        .iter()
        .map(|r| (false, r))
        .chain(plan_checks.iter().map(|r| (true, r)));
    for (plan_check, r) in tagged {
        let g = groups
            .entry((plan_check, role_key(r.role)))
            .or_insert_with(|| RoleCost {
                role: r.role,
                plan_check,
                runs: 0,
                tokens: Tokens::default(),
                cost_usd: 0.0,
                cost_is_estimate: false,
                startup_usd: 0.0,
                rewarm_usd: 0.0,
            });
        g.runs += 1;
        g.tokens.add(&r.totals.tokens);
        g.cost_usd += r.totals.cost_usd;
        g.cost_is_estimate |= r.totals.cost_is_estimate;
        g.startup_usd += r.startup.as_ref().and_then(|s| s.cost_usd).unwrap_or(0.0);
        g.rewarm_usd += r.rewarm.as_ref().and_then(|s| s.cost_usd).unwrap_or(0.0);
    }
    let mut out: Vec<RoleCost> = groups
        .into_values()
        .map(|mut g| {
            g.cost_usd = round_usd(g.cost_usd);
            g.startup_usd = round_usd(g.startup_usd);
            g.rewarm_usd = round_usd(g.rewarm_usd);
            g
        })
        .collect();
    out.sort_by(|a, b| b.cost_usd.total_cmp(&a.cost_usd));
    out
}

/// The plan checks' runs added up; `None` when the tree had none.
#[must_use]
pub fn planning(plan_checks: &[ReportRun]) -> Option<Totals> {
    let mut it = plan_checks.iter();
    let mut t = it.next()?.totals.clone();
    for r in it {
        t.add(&r.totals);
    }
    t.cost_usd = round_usd(t.cost_usd);
    Some(t)
}

fn role_key(r: RunRole) -> String {
    serde_json::to_value(r)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default()
}

fn round_usd(v: f64) -> f64 {
    (v * 10_000.0).round() / 10_000.0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn llm(input: u64, cache_read: u64, cache_write: u64, output: u64) -> Seg {
        let mut s = Seg::new(SegmentKind::Llm, 0, 1, "reply");
        s.tokens = Some(Tokens {
            input,
            output,
            cache_read,
            cache_write,
            cache_write_1h: 0,
        });
        s
    }

    fn totals(segs: &[Seg]) -> Totals {
        let mut t = Totals::default();
        for s in segs {
            if let Some(k) = &s.tokens {
                t.tokens.add(k);
            }
        }
        t
    }

    #[test]
    fn the_first_call_is_the_startup_and_a_cold_cache_is_a_rewarm() {
        let segs = vec![
            llm(3, 0, 30_000, 200),
            llm(3, 30_000, 2_000, 300),
            // Long wait: the cache is gone, everything is written again.
            llm(3, 0, 33_000, 100),
            llm(3, 33_000, 500, 100),
        ];
        let t = totals(&segs);
        let (s, r) = startup_of(&segs, &t, Some(1.0), 0.1);
        let s = s.unwrap();
        assert!(!s.warm);
        assert_eq!(s.tokens.cache_write, 30_000);
        assert_eq!(s.tokens.output, 0);
        let r = r.unwrap();
        assert_eq!((r.calls, r.tokens), (1, 32_303));
        let (sc, rc) = (s.cost_usd.unwrap(), r.cost_usd.unwrap());
        assert!(sc > 0.4 && sc < 0.5, "{sc}");
        assert!(rc > 0.4 && rc < 0.5, "{rc}");
    }

    #[test]
    fn a_shared_prefix_is_a_warm_start_and_a_run_without_calls_has_none() {
        let segs = vec![llm(3, 25_000, 4_000, 50)];
        let (s, r) = startup_of(&segs, &totals(&segs), None, 0.1);
        let s = s.unwrap();
        assert!(s.warm);
        assert_eq!(s.cost_usd, None);
        assert!(r.is_none());
        assert_eq!(
            startup_of(&[], &Totals::default(), Some(1.0), 0.1),
            (None, None)
        );
    }
}
