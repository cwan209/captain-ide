//! Taking back what no longer matters: asks and subscriptions of finished items.

use std::collections::HashMap;

use captain_core::{Ask, AskKind, AskListParams, AskState, RunRole};
use captain_protocol::{AskReason, CaptainError};

use super::escalate::NO_SIGN;
use super::unheard::news_on;
use super::{Observed, Subscriptions, ci_failed_line, pr_key_in_body};
use crate::domains::git::ship::outgrown::{CONFLICTS, NEEDS_YOU};
use crate::domains::subscriptions::answered::has_answer;
use crate::domains::subscriptions::pr_links::task_of_branch;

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

/// What the card about an event that nobody acted on (`escalate.rs`) says of the PR.
fn nobody_acted_on(body: &str) -> Option<&str> {
    let first = body.lines().next()?.strip_suffix(NO_SIGN)?;
    let at = first.rfind("\": PR ")?;
    first.get(at + 3..)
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
        self.store.query(|c| {
            c.ask_all(&AskListParams {
                state: Some(AskState::Open),
                route_to: Some("user".into()),
                ..AskListParams::default()
            })
        })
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

    /// A task taken up again hears of its PR's conflict itself: the card from when nobody was on it
    /// asked the person for what the agent was already doing (real Claude, 12/23).
    fn has_agent(&self, head: Option<&str>) -> Result<bool, CaptainError> {
        let Some(head) = head else {
            return Ok(false);
        };
        let Some(id) = self.store.query(|c| task_of_branch(c, head))? else {
            return Ok(false);
        };
        let live = captain_core::RunListParams {
            task_id: Some(id),
            live: Some(true),
            ..captain_core::RunListParams::default()
        };
        let live = self.store.query(|c| c.run_list(&live))?;
        Ok(live.items.iter().any(|r| r.role != RunRole::Verifier))
    }

    /// Asks about PRs that are no longer open or that no task made, or about a conflict that is settled or being
    /// settled: the last snapshot says merged/closed, or the PR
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
            // Shipping's own card, when an agent could not help, names no source, nor does `unheard`.
            let shipping = a.is_for(AskReason::PrNeedsYou);
            let silent = nobody_acted_on(&a.body);
            // Its agent had ended before it heard. It stayed after the merge (real Claude, 12/25).
            let unheard = news_on(&a.body);
            if unheard.is_some_and(|news| {
                let mut keys = news.lines().map(pr_key_in_body);
                let first = keys.next();
                keys.any(|k| Some(k) != first)
            }) {
                continue;
            }
            let about = match a.body.split_once(NEEDS_YOU) {
                Some((_, rest)) if shipping => rest,
                _ => silent.unwrap_or(&a.body),
            };
            let Some(key) = pr_key_in_body(about) else {
                continue;
            };
            let follows = |s: &&captain_core::Source| {
                s.kind.as_str() == "github-pr"
                    && self.store.query(|c| c.source_item(&s.id, key)).is_ok()
            };
            let source = if shipping || unheard.is_some() {
                let all = sources.values().filter(follows);
                all.max_by(|x, y| x.last_polled_at.cmp(&y.last_polled_at))
            } else {
                sources.get(&a.author)
            };
            let Some(source) = source else {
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
            let item = self.store.query(|c| c.source_item(&source.id, key));
            let of = |name: &str| item.as_ref().ok()?.snapshot.get(name)?.as_str();
            let trouble = if shipping {
                about.split([',', '.', '\n']).next()
            } else if silent.is_some() {
                about.split(" http").next()
            } else {
                about.lines().next()
            };
            let why = match of("state") {
                // Not followed any more: no longer one of the open PRs this source watches.
                None if item.is_err() => "is no longer open".to_owned(),
                Some(s @ ("MERGED" | "CLOSED")) => format!("is {}", s.to_lowercase()),
                _ if self.is_foreign_card(&a, source, (key, of("headRef")))? => {
                    "is not of a task here".to_owned()
                }
                _ if item.as_ref().is_ok_and(|i| has_answer(&a, &i.snapshot)) => {
                    "has an answer to that comment".to_owned()
                }
                _ if !trouble.is_some_and(|l| l.ends_with(CONFLICTS)) => continue,
                _ if of("mergeable") == Some("MERGEABLE") => "has no conflict any more".to_owned(),
                // It was filed because its agent, which can still be there, did not help.
                _ if shipping || silent.is_some() || unheard.is_some() => continue,
                _ if self.has_agent(of("headRef"))? => "is with its agent again".to_owned(),
                _ => continue,
            };
            self.dismiss(&a.id, format!("PR {key} {why} (closed by the daemon)"))?;
        }
        Ok(())
    }
}
