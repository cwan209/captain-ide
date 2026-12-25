//! News for an agent that ended before it heard. The person got the agent's own orders as a red
//! card ("You are handling this … Fix it now"), about a CI run that a newer commit had already made
//! moot (real Claude, 12/23).

use captain_core::{Task, TaskIntent};

use super::Subscriptions;
use crate::domains::git::ship::auto_pr;
use crate::domains::sources::pr_status::{PrStatus, pr_status_of};
use crate::domains::subscriptions::pr_links::prs_in;
use crate::domains::workspace_config::PullRequestMode;

/// Ends the news in a line to an agent; what follows are its orders.
pub(super) const HANDLING: &str = ". You are handling this;";
/// The same to a leader, before the task's id.
pub(super) const LEADING: &str = ". No run on task ";
pub(super) const LEADER_TOO: &str = ". you are handling this;";
/// A leader's copy of what another agent handles.
pub(super) const COPY: &str = ". FYI: run ";
/// How GitHub's source words it (`github_pr`), before the short commit.
const CI_FAILED: &str = ": CI failed on ";
/// An approval, with words or without: Quoll hears of it (`captain/service/pr_list.rs`).
pub(super) const APPROVED: &str = ": approved";
/// How the card ends.
const NOBODY: &str = " ended before it heard this, and nobody is on it.";

/// The news on such a card.
pub(super) fn news_on(body: &str) -> Option<&str> {
    let (news, last) = body.rsplit_once('\n')?;
    (last.starts_with("The agent") && last.ends_with(NOBODY)).then_some(news)
}

impl Subscriptions {
    /// `lines` without copies (who handles it has news of its own), without approvals (there is
    /// nothing to be on, real Claude 12/25), without news of a PR that was merged or closed since, and without failed CI of a commit that handed-over work has left
    /// behind: CI of the newer one is news of its own.
    pub(super) async fn still_true(&self, task: Option<&Task>, lines: &[String]) -> Vec<String> {
        let lines: Vec<String> = lines
            .iter()
            .filter(|l| !l.contains(COPY) && !l.contains(APPROVED) && !self.ended(l))
            .cloned()
            .collect();
        let handed_over = task.filter(|t| {
            matches!(t.intent, TaskIntent::Verify | TaskIntent::Done)
                // Else nobody pushes the newer commit.
                && auto_pr(&self.rt.config) != PullRequestMode::Off
        });
        let (Some(task), Some(head_of)) = (handed_over, &self.head_of) else {
            return lines;
        };
        if !lines.iter().any(|l| l.contains(CI_FAILED)) {
            return lines;
        }
        let Some(head) = head_of(task.id.clone()).await else {
            return lines;
        };
        let now = lines.iter().filter(|l| !left_behind(l, &head));
        now.cloned().collect()
    }

    /// Whether the PR `line` is about is no longer open, as last polled. A review of a PR merged a
    /// minute before asked the person to look after it (exploratory LD50, 12/23).
    fn ended(&self, line: &str) -> bool {
        let states = self.seen(line);
        !states.is_empty() && states.iter().all(|s| s.state != "OPEN")
    }

    /// How the PR `line` is about stands, as each source last saw it.
    pub(super) fn seen(&self, line: &str) -> Vec<PrStatus> {
        let Some((key, _)) = prs_in(line).into_iter().next() else {
            return Vec::new();
        };
        let states = self.store.query(|c| {
            let mut states = Vec::new();
            for source in c.source_list()? {
                let items = c.source_items(&source.id)?;
                states.extend(items.get(&key).and_then(|i| pr_status_of(&i.snapshot)));
            }
            Ok(states)
        });
        states.unwrap_or_default()
    }
}

fn left_behind(line: &str, head: &str) -> bool {
    line.split_once(CI_FAILED)
        .and_then(|(_, rest)| rest.split_whitespace().next())
        .is_some_and(|sha| !head.starts_with(sha))
}

/// What the person reads when no agent can be told: the news, without the agent's orders.
pub(super) fn card(task: Option<&Task>, lines: &[String]) -> String {
    let news: Vec<&str> = lines
        .iter()
        .map(|l| {
            [HANDLING, LEADING, LEADER_TOO]
                .iter()
                .find_map(|orders| l.split_once(orders))
                .map_or(l.as_str(), |(news, _)| news)
        })
        .collect();
    let whose = task.map_or_else(String::new, |t| format!(" of \"{}\"", t.title));
    format!("{}\nThe agent{whose}{NOBODY}", news.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_person_reads_no_orders_to_an_agent_or_a_leader() {
        let lines = [
            format!("PR a/b#1: CI failed on abc1234 https://x{HANDLING} fix it now"),
            format!(
                "PR a/b#1: conflicts https://x{LEADING}t_1 is live, so you are handling this; look"
            ),
            format!("PR a/b#1: new review by @kim https://x{LEADER_TOO} look"),
        ];
        assert_eq!(
            card(None, &lines),
            "PR a/b#1: CI failed on abc1234 https://x\nPR a/b#1: conflicts https://x\nPR a/b#1: new review by @kim https://x\nThe agent ended before it heard this, and nobody is on it."
        );
    }
}
