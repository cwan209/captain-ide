//! What a trial may spend (§21.3, §21.4): the `trials` section of `~/.captain/config.json`, its
//! presets, the variant list, the daily cap and the dry-run estimate.

use std::collections::BTreeMap;
use std::path::Path;

use captain_protocol::{CaptainError, ErrorCode};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Most variants one trial may run (§21.4).
pub const MAX_VARIANTS: usize = 4;

/// A day, for the daily cap. The daemon has no time zone code, so the cap is over the last 24 hours.
pub const DAY_MS: i64 = 24 * 60 * 60 * 1000;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Preset {
    pub variants: Vec<String>,
    pub verifier: Option<String>,
    pub budget_usd: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TrialsConfig {
    #[serde(default = "default_preset_name")]
    pub default_preset: String,
    #[serde(default = "default_presets")]
    pub presets: BTreeMap<String, Preset>,
    #[serde(default = "default_daily")]
    pub daily_budget_usd: f64,
    #[serde(default = "default_agent_max")]
    pub agent_max_budget_usd: f64,
}

fn default_preset_name() -> String {
    "quick".into()
}

fn default_presets() -> BTreeMap<String, Preset> {
    let p = |v: &[&str], budget: f64| Preset {
        variants: v.iter().map(|s| (*s).to_owned()).collect(),
        verifier: Some("sonnet".into()),
        budget_usd: Some(budget),
    };
    BTreeMap::from([
        (
            "quick".to_owned(),
            p(&["opus:high", "sonnet:high", "sonnet:medium"], 5.0),
        ),
        ("cheap".to_owned(), p(&["sonnet:medium", "haiku:high"], 2.0)),
    ])
}

const fn default_daily() -> f64 {
    30.0
}

const fn default_agent_max() -> f64 {
    5.0
}

impl Default for TrialsConfig {
    fn default() -> Self {
        Self {
            default_preset: default_preset_name(),
            presets: default_presets(),
            daily_budget_usd: default_daily(),
            agent_max_budget_usd: default_agent_max(),
        }
    }
}

/// `trials` in `home/config.json`, read at each use; missing or invalid means the §21.3 defaults
/// (an invalid section is logged, not fatal: a typo must not stop the daemon).
#[must_use]
pub fn load(home: &Path) -> TrialsConfig {
    let Ok(raw) = std::fs::read_to_string(home.join("config.json")) else {
        return TrialsConfig::default();
    };
    let Ok(Value::Object(obj)) = serde_json::from_str::<Value>(&raw) else {
        return TrialsConfig::default();
    };
    let Some(section) = obj.get("trials") else {
        return TrialsConfig::default();
    };
    match serde_json::from_value::<TrialsConfig>(section.clone()) {
        Ok(c) => c,
        Err(e) => {
            tracing::warn!(error = %e, "config.json: ignoring \"trials\"");
            TrialsConfig::default()
        }
    }
}

/// One variant: a model and an optional effort.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VariantSpec {
    pub model: String,
    pub effort: Option<String>,
}

fn validation(msg: impl Into<String>) -> CaptainError {
    CaptainError::new(ErrorCode::Validation, msg)
}

/// `opus:high,sonnet` (commas inside items allowed, as `--variants a,b` arrives as one item).
pub fn parse_variants(items: &[String]) -> Result<Vec<VariantSpec>, CaptainError> {
    let mut out = Vec::new();
    for item in items.iter().flat_map(|s| s.split(',')) {
        let item = item.trim();
        if item.is_empty() {
            continue;
        }
        let (model, effort) = match item.split_once(':') {
            Some((m, e)) => (m.trim(), Some(e.trim())),
            None => (item, None),
        };
        if model.is_empty() || effort.is_some_and(str::is_empty) {
            return Err(validation(format!(
                "variant \"{item}\" is not model or model:effort"
            )));
        }
        out.push(VariantSpec {
            model: model.to_owned(),
            effort: effort.map(str::to_owned),
        });
    }
    if out.is_empty() {
        return Err(validation("a trial needs at least one variant"));
    }
    if out.len() > MAX_VARIANTS {
        return Err(validation(format!(
            "a trial runs at most {MAX_VARIANTS} variants, not {}",
            out.len()
        )));
    }
    Ok(out)
}

/// What one trial start asks for, once presets are resolved.
#[derive(Debug, Clone, PartialEq)]
pub struct Resolved {
    pub variants: Vec<VariantSpec>,
    pub verifier: String,
    pub budget_usd: f64,
}

/// Variants, verifier and budget from the call, filling gaps from the preset (named, else none).
pub fn resolve(
    cfg: &TrialsConfig,
    variants: Option<&[String]>,
    preset: Option<&str>,
    budget_usd: Option<f64>,
    verifier: Option<&str>,
    default_verifier: &str,
) -> Result<Resolved, CaptainError> {
    let preset = match preset {
        Some(name) => Some(cfg.presets.get(name).ok_or_else(|| {
            validation(format!("no trial preset \"{name}\"")).with_hint(format!(
                "presets: {}",
                cfg.presets.keys().cloned().collect::<Vec<_>>().join(", ")
            ))
        })?),
        None => None,
    };
    let listed = match (variants, preset) {
        (Some(v), _) if !v.is_empty() => v.to_vec(),
        (_, Some(p)) => p.variants.clone(),
        _ => {
            return Err(validation("give --variants or --preset"));
        }
    };
    let variants = parse_variants(&listed)?;
    let budget_usd = budget_usd
        .or_else(|| preset.and_then(|p| p.budget_usd))
        .ok_or_else(|| {
            validation("a trial needs a budget (--budget, in USD)")
                .with_hint("every trial must be capped (§21.4)")
        })?;
    if !(budget_usd.is_finite() && budget_usd > 0.0) {
        return Err(validation("the budget must be a positive number of USD"));
    }
    let cap = per_variant_cap(budget_usd, variants.len());
    if cap + 1e-9 < MIN_VARIANT_CAP_USD {
        #[allow(clippy::cast_precision_loss)]
        let need = MIN_VARIANT_CAP_USD * variants.len() as f64;
        return Err(validation(format!(
            "each variant's cap would be ${cap:.2}, below one turn's cost"
        ))
        .with_hint(format!(
            "use --budget {need:.2} or more for {} variant(s): Claude checks the cap at turn end, so a cap this small only measures overspend",
            variants.len()
        )));
    }
    let verifier = verifier
        .map(str::to_owned)
        .or_else(|| preset.and_then(|p| p.verifier.clone()))
        .unwrap_or_else(|| default_verifier.to_owned());
    Ok(Resolved {
        variants,
        verifier,
        budget_usd,
    })
}

/// Refuse a trial the daily cap can't cover: its whole budget may be spent.
pub fn check_daily(
    cfg: &TrialsConfig,
    spent_usd: f64,
    budget_usd: f64,
) -> Result<(), CaptainError> {
    let remaining = remaining(cfg, spent_usd);
    if budget_usd > remaining + 1e-9 {
        return Err(validation(format!(
            "the daily trial budget is ${:.2}; ${spent_usd:.2} spent in the last 24 hours leaves ${remaining:.2}, less than this trial's ${budget_usd:.2}",
            cfg.daily_budget_usd
        ))
        .with_hint("lower --budget, or raise trials.dailyBudgetUsd in ~/.captain/config.json")
        .with_data(json!({ "reason": "daily_budget", "remainingUsd": remaining })));
    }
    Ok(())
}

/// A trial whose past cost says it will not fit is refused before it spends anything (§21.4): its
/// variants would only stop at their caps, with nothing to compare. No history, no refusal.
pub fn check_estimate(
    est: &Estimate,
    budget_usd: f64,
    remaining_usd: f64,
) -> Result<(), CaptainError> {
    let Some(total) = est.total_usd else {
        return Ok(());
    };
    let limit = budget_usd.min(remaining_usd);
    if total > limit + 1e-9 {
        let what = if budget_usd <= remaining_usd {
            format!("its budget of ${budget_usd:.2}")
        } else {
            format!("the ${remaining_usd:.2} left of today's trial budget")
        };
        return Err(validation(format!(
            "past trials on tasks of this size cost ${total:.2} for these variants, more than {what}"
        ))
        .with_hint("raise --budget, run fewer variants, or check the estimate with --dry-run")
        .with_data(json!({
            "reason": "estimate_over_budget",
            "estimateUsd": total,
            "budgetUsd": budget_usd,
            "remainingUsd": remaining_usd,
        })));
    }
    Ok(())
}

#[must_use]
pub fn remaining(cfg: &TrialsConfig, spent_usd: f64) -> f64 {
    (cfg.daily_budget_usd - spent_usd).max(0.0)
}

/// The dry-run estimate (§21.3): each variant's average cost in finished trials, matched as
/// closely as history allows (`Trials::estimate_for`), else nothing to go on.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Estimate {
    pub per_variant_usd: Vec<Option<f64>>,
    pub total_usd: Option<f64>,
    pub samples: i64,
    pub basis: &'static str,
}

/// One average for every variant.
#[must_use]
pub fn estimate(avg: Option<f64>, samples: i64, variants: usize) -> Estimate {
    estimate_each(&vec![(avg, samples); variants])
}

/// `(average, samples)` per variant. The total is the sum of the per-variant figures as shown,
/// so the card's numbers add up (1.23 × 3 is 3.69, not round(3.702) = 3.70); it is known only
/// when every variant has history.
#[must_use]
pub fn estimate_each(found: &[(Option<f64>, i64)]) -> Estimate {
    let per: Vec<Option<f64>> = found
        .iter()
        .map(|&(a, n)| a.filter(|_| n > 0).map(round_cents))
        .collect();
    let samples = found
        .iter()
        .filter(|(a, _)| a.is_some())
        .map(|(_, n)| *n)
        .sum();
    if per.iter().all(Option::is_none) {
        return Estimate {
            per_variant_usd: per,
            total_usd: None,
            samples: 0,
            basis: "none",
        };
    }
    let total = per
        .iter()
        .try_fold(0.0, |t, v| v.map(|v| t + v))
        .map(round_cents);
    Estimate {
        per_variant_usd: per,
        total_usd: total,
        samples,
        basis: "history",
    }
}

/// The smallest per-variant cap (§21.4). Claude checks `--max-budget-usd` only when a turn ends, and
/// a first turn's cache write alone has cost sonnet $0.045 (12/19 acceptance), so a smaller cap
/// stops a variant after it has already spent more than the cap. Haiku variants cost ~$0.005.
pub const MIN_VARIANT_CAP_USD: f64 = 0.10;

/// Each variant's `--max-budget-usd`: the budget split evenly (§21.4).
#[must_use]
pub fn per_variant_cap(budget_usd: f64, variants: usize) -> f64 {
    #[allow(clippy::cast_precision_loss)]
    let n = variants.max(1) as f64;
    // Rounded down to a cent, so N caps never add up to more than the budget.
    (budget_usd / n * 100.0).floor() / 100.0
}

/// What was spent, to a tenth of a cent: a small trial's $0.073 must not read as $0.07, while
/// float noise from summing runs (0.07300000001) still goes.
#[must_use]
pub fn round_mills(usd: f64) -> f64 {
    (usd * 10_000.0).round() / 10_000.0
}

#[must_use]
pub fn round_cents(usd: f64) -> f64 {
    (usd * 100.0).round() / 100.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn variants_parse_from_one_or_many_items() {
        let v = parse_variants(&["opus:high,sonnet:medium".into(), "haiku".into()]).unwrap();
        assert_eq!(
            v,
            [
                VariantSpec {
                    model: "opus".into(),
                    effort: Some("high".into())
                },
                VariantSpec {
                    model: "sonnet".into(),
                    effort: Some("medium".into())
                },
                VariantSpec {
                    model: "haiku".into(),
                    effort: None
                },
            ]
        );
        assert!(parse_variants(&["a,b,c,d,e".into()]).is_err());
        assert!(parse_variants(&[" , ".into()]).is_err());
        assert!(parse_variants(&["opus:".into()]).is_err());
    }

    #[test]
    fn preset_fills_what_the_call_leaves_out() {
        let cfg = TrialsConfig::default();
        let r = resolve(&cfg, None, Some("cheap"), None, None, "opus").unwrap();
        assert_eq!(r.variants.len(), 2);
        assert_eq!(r.verifier, "sonnet");
        assert!((r.budget_usd - 2.0).abs() < 1e-9);
        let r = resolve(
            &cfg,
            Some(&["haiku".into()]),
            Some("quick"),
            Some(1.0),
            Some("opus"),
            "x",
        )
        .unwrap();
        assert_eq!(r.variants.len(), 1);
        assert_eq!(r.verifier, "opus");
        assert!(resolve(&cfg, Some(&["haiku".into()]), None, None, None, "x").is_err());
        assert!(resolve(&cfg, None, None, Some(1.0), None, "x").is_err());
        assert!(resolve(&cfg, None, Some("nope"), Some(1.0), None, "x").is_err());
        assert!(resolve(&cfg, Some(&["haiku".into()]), None, Some(0.0), None, "x").is_err());
        // 12/19: $0.05 over two variants let sonnet spend $0.045 against a $0.025 cap.
        let two = ["sonnet:low".to_owned(), "haiku".to_owned()];
        let small = resolve(&cfg, Some(&two), None, Some(0.05), None, "x").unwrap_err();
        assert_eq!(small.code(), ErrorCode::Validation);
        assert!(resolve(&cfg, Some(&two), None, Some(0.2), None, "x").is_ok());
    }

    #[test]
    fn daily_cap_carries_what_is_left() {
        let cfg = TrialsConfig::default();
        assert!(check_daily(&cfg, 20.0, 10.0).is_ok());
        let err = check_daily(&cfg, 26.0, 5.0).unwrap_err();
        assert_eq!(err.code(), ErrorCode::Validation);
        let data = err.body.data.clone().unwrap();
        assert_eq!(data["reason"], "daily_budget");
        assert!((data["remainingUsd"].as_f64().unwrap() - 4.0).abs() < 1e-9);
    }

    #[test]
    fn caps_never_exceed_the_budget() {
        assert!((per_variant_cap(5.0, 3) - 1.66).abs() < 1e-9);
        assert!((per_variant_cap(6.0, 2) - 3.0).abs() < 1e-9);
        assert_eq!(estimate(None, 0, 3).basis, "none");
        let none = estimate(None, 0, 3);
        assert!(check_estimate(&none, 0.01, 0.0).is_ok());
        let past = estimate(Some(1.0), 4, 3);
        assert!(check_estimate(&past, 3.0, 10.0).is_ok());
        let err = check_estimate(&past, 2.0, 10.0).unwrap_err();
        assert_eq!(err.code(), ErrorCode::Validation);
        assert!(check_estimate(&past, 5.0, 2.5).is_err());
        let mixed = estimate_each(&[(Some(1.0), 3), (Some(0.004), 2)]);
        assert_eq!(mixed.per_variant_usd, vec![Some(1.0), Some(0.0)]);
        assert_eq!(mixed.total_usd, Some(1.0));
        assert_eq!(mixed.samples, 5);
        let partial = estimate_each(&[(Some(1.0), 3), (None, 0)]);
        assert_eq!((partial.total_usd, partial.basis), (None, "history"));
        let e = estimate(Some(1.234), 4, 3);
        assert_eq!(e.per_variant_usd, [Some(1.23); 3]);
        assert_eq!(e.total_usd, Some(3.69));
        assert!((round_mills(0.073_000_000_1) - 0.073).abs() < 1e-12);
    }

    #[test]
    fn config_section_overrides_defaults() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(
            d.path().join("config.json"),
            r#"{"trials": {"dailyBudgetUsd": 10, "presets": {"solo": {"variants": ["haiku"], "budgetUsd": 1}}}}"#,
        )
        .unwrap();
        let c = load(d.path());
        assert!((c.daily_budget_usd - 10.0).abs() < 1e-9);
        assert!((c.agent_max_budget_usd - 5.0).abs() < 1e-9);
        assert_eq!(c.presets.keys().collect::<Vec<_>>(), ["solo"]);
        std::fs::write(d.path().join("config.json"), r#"{"trials": {"daily": 1}}"#).unwrap();
        assert_eq!(load(d.path()), TrialsConfig::default());
    }
}
