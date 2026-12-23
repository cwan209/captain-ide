//! Taking back what no longer matters: asks and subscriptions of finished items.

use std::collections::HashMap;

use captain_core::{Ask, AskKind, AskListParams, AskState};
use captain_protocol::{AskReason, CaptainError};
use serde_json::Value;

use super::{Observed, Subscriptions, ci_failed_line, pr_key_in_body};
use crate::domains::git::ship::outgrown::NEEDS_YOU;

/// The trouble `a` tells of, when it is a card about the PR at `url`.
fn trouble<'a>(a: &'a Ask, source_id: &str, url: &str) -> Option<&'a str> {
    if a.state != AskState::Open || a.kind != AskKind::Event || url.is_empty() {
        return None;
    }
    if a.author.strip_prefix("source:") == Some(source_id) {
        let mut lines = a.body.split('\n');
        let first = lines.next()?;
        return (lines.next() == Some(url)).then_some(first);
    }
    // Shipping's own, when an agent could not help. What the agent said comes after it.
    if !a.is_for(AskReason::PrNeedsYou) || !a.body.lines().any(|l| l == url) {
        return None;
    }
    let rest = a.body.split_once(NEEDS_YOU)?.1;
    rest.split([',', '.']).next()
}

/// Whether a change of this kind settles it.
fn settles(kind: &str, trouble: &str) -> bool {
    match kind {
        "pr.merged" | "pr.closed" => true,
        "pr.ci_passed" => ci_failed_line(trouble) || trouble.contains("its CI fails"),
        "pr.approved" => [": changes requested", "asked for changes"]
            .iter()
            .any(|w| trouble.contains(w)),
        _ => false,
    }
}

impl Subscriptions {
    fn open_user_asks(&self) -> Result<Vec<Ask>, CaptainError> {
        Ok(self
            .store
            .query(|c| {
                c.ask_list(&AskListParams {
                    state: Some(AskState::Open),
                    route_to: Some("user".into()),
                    limit: Some(500),
                    ..AskListParams::default()
                })
            })?
            .items)
    }

    fn dismiss(&self, id: &str, reason: String) -> Result<(), CaptainError> {
        let p = captain_core::domains::asks::DismissParams {
            id: id.to_owned(),
            reason: Some(reason),
        };
        self.store
            .command_as("system", |c, ctx| c.ask_dismiss(ctx, &p))?;
        Ok(())
    }

    /// Needs-you items a later change made moot: a merged or closed PR retires every open card the
    /// daemon filed about it, passing CI and an approval those about that. Nothing a person or an
    /// agent wrote is ever closed here.
    pub(super) fn retire_stale(&self, observed: &[Observed]) -> Result<(), CaptainError> {
        const SETTLING: [&str; 4] = ["pr.merged", "pr.closed", "pr.ci_passed", "pr.approved"];
        let settling = |o: &&Observed| SETTLING.contains(&o.change.kind.as_str());
        if !observed.iter().any(|o| settling(&o)) {
            return Ok(());
        }
        let mut open = self.open_user_asks()?;
        for o in observed.iter().filter(settling) {
            for a in &mut open {
                if !trouble(a, &o.source_id, o.url()).is_some_and(|t| settles(&o.change.kind, t)) {
                    continue;
                }
                self.dismiss(
                    &a.id,
                    format!("{} (closed by the daemon)", o.change.summary),
                )?;
                a.state = AskState::Dismissed;
            }
        }
        Ok(())
    }

    /// Asks about PRs that are no longer open: the last snapshot says merged/closed, or the PR
    /// has dropped out of the source. Run at start and after every poll, and only once the source
    /// has polled since the ask was filed, so an item is never "missing" just because nobody
    /// looked yet.
    pub fn retire_finished(&self) -> Result<(), CaptainError> {
        let open = self.open_user_asks()?;
        let sources: HashMap<String, captain_core::Source> = self
            .store
            .query(captain_core::Core::source_list)?
            .into_iter()
            .map(|s| (format!("source:{}", s.id), s))
            .collect();
        for a in open {
            if a.kind != AskKind::Event {
                continue;
            }
            let Some(source) = sources.get(&a.author) else {
                continue;
            };
            if source.kind.as_str() != "github-pr" {
                continue;
            }
            let Some(polled) = &source.last_polled_at else {
                continue;
            };
            if polled.as_str() <= a.created_at.as_str() {
                continue;
            }
            let Some(key) = pr_key_in_body(&a.body) else {
                continue;
            };
            let state = match self.store.query(|c| c.source_item(&source.id, key)) {
                Ok(it) => it
                    .snapshot
                    .get("state")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                // Not followed any more: no longer one of the open PRs this source watches.
                Err(_) => Some("GONE".into()),
            };
            let why = match state.as_deref() {
                Some("GONE") => "is no longer open".to_owned(),
                Some(s @ ("MERGED" | "CLOSED")) => format!("is {}", s.to_lowercase()),
                _ => continue,
            };
            self.dismiss(&a.id, format!("PR {key} {why} (closed by the daemon)"))?;
        }
        Ok(())
    }
}
