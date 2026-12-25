//! Checks that could not run (`sources/stuck.rs`): no agent can help, so the person gets one card
//! for all the PRs that wait, and it goes when none does.

use std::collections::BTreeMap;

use captain_core::Ask;
use captain_protocol::CaptainError;
use serde_json::Value;

use super::foreign::{named, of_a_task};
use super::{Observed, Subscriptions, event_ask, fence};
use crate::domains::sources::failing;
use crate::domains::sources::stuck::{CI_STUCK, is_stuck};
use crate::domains::subscriptions::pr_links::prs_in;

/// Starts the card.
const CANNOT_RUN: &str = "Checks could not run on ";

/// What the card says of the checks: the same words, the same card.
fn checks(body: &str) -> Option<&str> {
    body.strip_prefix(CANNOT_RUN)?.lines().nth(1)
}

fn card(checks: &str, of: &[&Observed]) -> String {
    let n = of.len();
    let mut lines = vec![
        format!(
            "{CANNOT_RUN}{n} pull request{}. No test failed: the machine that runs them reported an error, and it has not run them again since.",
            if n == 1 { "" } else { "s" }
        ),
        checks.to_owned(),
    ];
    let said = of
        .iter()
        .filter_map(|o| o.change.data.get("stuck")?.as_str())
        .find(|s| !s.is_empty());
    lines.extend(said.map(|s| fence("GitHub", s, 300)));
    lines.extend(of.iter().map(|o| o.url().to_owned()));
    lines.join("\n")
}

impl Subscriptions {
    /// Whether anybody would hear of the PR's red CI: it is a task's, or a watch asks for it.
    fn matters(&self, o: &Observed) -> Result<bool, CaptainError> {
        let head = o.change.data.get("headRef").and_then(Value::as_str);
        if self.store.query(|c| of_a_task(c, &o.item_key, head))? {
            return Ok(true);
        }
        let mut red = o.clone();
        red.change.kind = "pr.ci_failed".into();
        for sub in self.matching(&red, false)? {
            if !self.is_foreign(&sub, &red)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// One card for each check that cannot run, unless one is open.
    pub(super) fn cannot_run(&self, observed: &[Observed]) -> Result<(), CaptainError> {
        let mut by_checks: BTreeMap<(&str, String), Vec<&Observed>> = BTreeMap::new();
        for o in observed.iter().filter(|o| o.change.kind == CI_STUCK) {
            if self.matters(o)? {
                let names = failing::line(&o.change.data).unwrap_or_default();
                by_checks.entry((&o.source_id, names)).or_default().push(o);
            }
        }
        if by_checks.is_empty() {
            return Ok(());
        }
        self.retire_stuck()?;
        let open = self.open_user_asks()?;
        for ((source, names), of) in by_checks {
            if open.iter().any(|a| checks(&a.body) == Some(&names)) {
                continue;
            }
            let p = event_ask(card(&names, &of), None);
            self.store
                .command_as(&format!("source:{source}"), |c, ctx| c.ask_create(ctx, &p))?;
        }
        Ok(())
    }

    /// Closes the cards whose PRs all moved on, and no other PR of a task is stuck either: that one
    /// got no card of its own.
    pub(super) fn retire_stuck(&self) -> Result<(), CaptainError> {
        for a in self.open_user_asks()? {
            let Some(source) = a.author.strip_prefix("source:") else {
                continue;
            };
            if checks(&a.body).is_some() && !self.any_stuck(source, &a)? {
                let why = "the checks ran, or the PRs moved on (closed by the daemon)";
                self.dismiss(&a.id, why.to_owned())?;
            }
        }
        Ok(())
    }

    fn any_stuck(&self, source: &str, a: &Ask) -> Result<bool, CaptainError> {
        let on_card = prs_in(&a.body);
        self.store.query(|c| {
            let source = c.source_get(source)?;
            for (key, it) in c.source_items(&source.id)? {
                if !is_stuck(&it.snapshot, &it.seen_keys) {
                    continue;
                }
                let head = it.snapshot.get("headRef").and_then(Value::as_str);
                if on_card.iter().any(|(k, _)| *k == key)
                    || named(&source, &key)
                    || of_a_task(c, &key, head)?
                {
                    return Ok(true);
                }
            }
            Ok(false)
        })
    }
}
