//! What a trial may spend (§21.3, §21.4): the `trials` section of `~/.captain/config.json`, its
//! presets, the variant list, the daily cap and the dry-run estimate.

use std::collections::BTreeMap;
use std::path::Path;

use captain_protocol::{CaptainError, ErrorCode};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::domains::tasks::input::{check_effort, check_model};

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

/// `trials` in `home/config.json`, read at each use; missing means the §21.3 defaults.
fn read(home: &Path) -> Result<TrialsConfig, String> {
    let raw = match std::fs::read_to_string(home.join("config.json")) {
        Ok(raw) => raw,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(TrialsConfig::default()),
        Err(e) => return Err(format!("config.json cannot be read: {e}")),
    };
    let obj = match serde_json::from_str::<Value>(&raw) {
        Ok(Value::Object(o)) => o,
        Ok(_) => return Err("config.json: not a JSON object".to_owned()),
        Err(e) => return Err(format!("config.json is not JSON: {e}")),
    };
    obj.get("trials").map_or_else(
        || Ok(TrialsConfig::default()),
        |section| {
            serde_json::from_value(section.clone())
                .map_err(|e| format!("config.json: \"trials\" is wrong, {e}"))
        },
    )
}

/// To show; a section that cannot be read shows as the defaults (a typo must not stop the daemon).
#[must_use]
pub fn load(home: &Path) -> TrialsConfig {
    read(home).unwrap_or_else(|e| {
        tracing::warn!(error = e, "showing the default trial settings");
        TrialsConfig::default()
    })
}

/// To spend money by. The default daily cap is higher than one a person sets to save money, so a
/// file that cannot be read starts no trial instead of falling back to it.
pub fn load_to_spend(home: &Path) -> Result<TrialsConfig, CaptainError> {
    read(home).map_err(|e| {
        validation(format!("your settings can't be used: {e}"))
            .with_hint("correct the file in Captain's folder, then start it again")
    })
}

/// One variant: a model and an optional effort.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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
        check_model(model)?;
        effort.map_or(Ok(()), check_effort)?;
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
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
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
    verifier.map_or(Ok(()), check_model)?;
    let budget_usd = budget_usd
        .or_else(|| preset.and_then(|p| p.budget_usd))
        .ok_or_else(|| {
            validation("a trial needs a budget (--budget, in USD)")
                .with_hint("every trial must be capped (§21.4)")
        })?;
    if !(budget_usd.is_finite() && budget_usd > 0.0) {
        return Err(validation("the budget must be a positive number of USD"));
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

/// Where one variant's estimate came from.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Found {
    /// `(average, samples)` from past trials; `samples == 0` means nothing to go on.
    History(Option<f64>, i64),
    /// No history for the model: its family's floor (`family_floor`).
    Floor(f64),
}

/// One average for every variant.
#[must_use]
pub fn estimate(avg: Option<f64>, samples: i64, variants: usize) -> Estimate {
    estimate_each(&vec![Found::History(avg, samples); variants])
}

/// The total is the sum of the per-variant figures as shown, so the card's numbers add up
/// (1.23 × 3 is 3.69, not round(3.702) = 3.70); it is known only when every variant has a
/// figure. `basis` and `samples` speak of history only.
#[must_use]
pub fn estimate_each(found: &[Found]) -> Estimate {
    let per: Vec<Option<f64>> = found
        .iter()
        .map(|f| match *f {
            Found::History(a, n) => a.filter(|_| n > 0).map(round_cents),
            Found::Floor(f) => Some(round_cents(f)),
        })
        .collect();
    let samples: i64 = found
        .iter()
        .map(|f| match *f {
            Found::History(Some(_), n) => n,
            _ => 0,
        })
        .sum();
    let total = per
        .iter()
        .try_fold(0.0, |t, v| v.map(|v| t + v))
        .map(round_cents);
    Estimate {
        per_variant_usd: per,
        total_usd: total,
        samples,
        basis: if samples > 0 { "history" } else { "none" },
    }
}

/// A model whose family `family_floor` knows; other names get the generic floor.
#[must_use]
pub fn known_family(model: &str) -> bool {
    let m = model.to_ascii_lowercase();
    ["opus", "sonnet", "haiku", "fable", "mythos"]
        .iter()
        .any(|f| m.contains(f))
}

/// The least one model call can cost, by model family (§21.4): Claude checks `--max-budget-usd`
/// only when a turn ends, and a first turn's prompt-cache write can exceed a small cap on its own.
/// From the 12/19 Mac mini runs: opus:low spent $0.222 on its first turn, sonnet:low $0.045, a
/// whole haiku variant ~$0.005; each floor leaves headroom over what was seen. Fable and Mythos
/// cost about twice opus per token. Unknown models get the sonnet floor.
#[must_use]
pub fn family_floor(model: &str) -> f64 {
    let m = model.to_ascii_lowercase();
    if m.contains("fable") || m.contains("mythos") {
        0.50
    } else if m.contains("opus") {
        0.25
    } else if m.contains("haiku") {
        0.02
    } else {
        0.10
    }
}

/// Refuse caps below what a variant's model can spend on one turn: the built-in floor, or the
/// most a single call of that model cost before (`first_turn`). Such a cap only measures overspend.
pub fn check_floors(
    variants: &[VariantSpec],
    budget_usd: f64,
    first_turn: impl Fn(&str) -> Option<f64>,
) -> Result<(), CaptainError> {
    let cap = per_variant_cap(budget_usd, variants.len());
    let mut need: Option<(f64, &str, &'static str)> = None;
    for v in variants {
        let built_in = family_floor(&v.model);
        let (floor, from) = match first_turn(&v.model) {
            Some(seen) if seen > built_in => (seen, "its most expensive single turn so far"),
            _ => (built_in, "the built-in floor for its model family"),
        };
        if cap + 1e-9 < floor && need.is_none_or(|(f, _, _)| floor > f) {
            need = Some((floor, v.model.as_str(), from));
        }
    }
    let Some((floor, model, from)) = need else {
        return Ok(());
    };
    #[allow(clippy::cast_precision_loss)]
    let budget = (floor * variants.len() as f64 * 100.0).ceil() / 100.0;
    Err(validation(format!(
        "each variant's cap would be ${cap:.2}, below one turn of {model} (${floor:.2}, {from})"
    ))
    .with_hint(format!(
        "use --budget {budget:.2} or more for {} variant(s): Claude checks the cap only when a turn ends, so a smaller cap only measures overspend",
        variants.len()
    ))
    .with_data(json!({ "reason": "cap_below_first_turn", "model": model, "floorUsd": floor })))
}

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
    }

    #[test]
    fn caps_below_one_turn_are_refused() {
        let v = |items: &[&str]| parse_variants(&[items.join(",")]).unwrap();
        let none = |_: &str| None;
        // 12/19: $0.05 over two variants let sonnet spend $0.045 against a $0.025 cap.
        let two = v(&["sonnet:low", "haiku"]);
        let small = check_floors(&two, 0.05, none).unwrap_err();
        assert_eq!(small.code(), ErrorCode::Validation);
        assert!(check_floors(&two, 0.2, none).is_ok());
        // opus:low spent $0.222 on one turn against a $0.10 cap.
        let opus = v(&["opus:low", "sonnet"]);
        assert!(check_floors(&opus, 0.2, none).is_err());
        assert!(check_floors(&opus, 0.5, none).is_ok());
        // History above the built-in floor wins.
        let seen = |m: &str| (m == "opus").then_some(0.4);
        let err = check_floors(&v(&["opus"]), 0.3, seen).unwrap_err();
        assert!(
            err.to_string().contains("most expensive single turn"),
            "{err}"
        );
        // Cheap models stay cheap to try.
        assert!(check_floors(&v(&["haiku", "haiku"]), 0.05, none).is_ok());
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
        let mixed = estimate_each(&[Found::History(Some(1.0), 3), Found::History(Some(0.004), 2)]);
        assert_eq!(mixed.per_variant_usd, vec![Some(1.0), Some(0.0)]);
        assert_eq!(mixed.total_usd, Some(1.0));
        assert_eq!(mixed.samples, 5);
        let partial = estimate_each(&[Found::History(Some(1.0), 3), Found::History(None, 0)]);
        assert_eq!((partial.total_usd, partial.basis), (None, "history"));
        // A model never tried is priced at its family's floor, not at other models' average.
        let floor = estimate_each(&[
            Found::History(Some(0.04), 2),
            Found::Floor(family_floor("opus")),
        ]);
        assert_eq!(floor.per_variant_usd, vec![Some(0.04), Some(0.25)]);
        assert_eq!((floor.total_usd, floor.samples), (Some(0.29), 2));
        let fresh = estimate_each(&[Found::Floor(0.25)]);
        assert_eq!(
            (fresh.basis, fresh.samples, fresh.total_usd),
            ("none", 0, Some(0.25))
        );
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
        assert!(load_to_spend(d.path()).is_err());
    }
}
