//! #0 on the eval tab: the task's own work beside the versions (Luke 12/21: evals mostly run on
//! finished tasks, so what shipped is the yardstick). It cannot be picked, and its time is left
//! out: its agent's session also waited and slept, so it says nothing next to theirs.

use super::cards::{Card, Meter};
use super::labels::{Look, diff_label, usd, verdict_label, whose_check};
use super::model::{Baseline, TrialView, Verify};
use super::race::{criteria, own_part};
use crate::t;
use crate::ui::status_ring::Ring;

/// The verifier's check count when every verified variant has the same one.
fn eval_total(t: &TrialView) -> Option<u32> {
    let mut totals = t
        .variants
        .iter()
        .filter_map(|v| v.verify.as_ref().and_then(|x| x.total));
    let first = totals.next()?;
    totals.all(|x| x == first).then_some(first)
}

/// `own_cost`: what the task itself has cost, evals left out; none when nobody counted it.
pub(super) fn card(t: &TrialView, b: &Baseline, own_cost: Option<f64>, acceptance: &str) -> Card {
    let verify = b.verdict.as_ref().map(|v| Verify {
        verdict: Some(v.verdict.clone()),
        passed: v.passed,
        total: v.total,
        ..Verify::default()
    });
    let (word, look) = match &verify {
        Some(v) => verdict_label(Some(v)),
        None => (t!("没验收过", "Not checked").into(), Look::Dim),
    };
    let passed = look == Look::Success;
    let ring = match look {
        Look::Success => Ring::Done,
        Look::Caution => Ring::Failed,
        Look::Plain | Look::Dim => Ring::Todo,
    };
    let total = verify.and_then(|v| v.total);
    Card {
        no: 0,
        name: t!("#0 原来的", "#0 original").into(),
        tag: "",
        ring,
        word,
        look,
        diff: diff_label(Some(&b.diff)),
        criteria: if passed {
            criteria(acceptance, total)
        } else {
            Vec::new()
        },
        report: vec![whose_check(b, eval_total(t))],
        meters: own_cost
            .map(|c| Meter {
                label: t!("花费", "Cost"),
                value: usd(c),
                look: Look::Plain,
                filled: own_part(t, c),
            })
            .into_iter()
            .collect(),
        stages: None,
        comparable: true,
    }
}
