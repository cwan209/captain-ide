//! News for an agent that ended before it heard. The person got the agent's own orders as a red
//! card ("You are handling this … Fix it now"), about a CI run that a newer commit had already made
//! moot (real Claude, 12/23).

use captain_core::{RunListParams, RunRole, Task, TaskIntent};
use serde_json::Value;

use super::Subscriptions;
use crate::clock::ms_from_iso;
use crate::domains::git::ship::auto_pr;
use crate::domains::sources::pr_status::{PrStatus, pr_status_of};
use crate::domains::subscriptions::own_words::WHAT_TO_DO;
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
/// Someone's words on the PR, before their login.
const WORDS_OF: [&str; 3] = [
    ": new review by @",
    ": new comment by @",
    ": changes requested by @",
];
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

    /// `lines` without those about what the person wrote on GitHub themselves: Quoll hears of them,
    /// as it does once the task is done (`captain/service/pr_theirs.rs`). They wrote "I answer Dana
    /// myself", did so, and got a card about their own comment (real Claude, 12/26). While Quoll
    /// does not run, the card is all there is.
    pub(super) async fn without_their_own(
        &self,
        task: Option<&Task>,
        lines: Vec<String>,
    ) -> Vec<String> {
        let (own, others): (Vec<String>, Vec<String>) =
            lines.iter().cloned().partition(|l| self.is_by_them(l));
        if own.is_empty() || !self.quoll_runs() {
            return lines;
        }
        let rc = self.rt.run_control();
        if let Err(e) = rc.notify_captain(&for_quoll(task, &own)).await {
            tracing::warn!(error = %e, "Quoll does not hear what the person wrote on their PR");
            return lines;
        }
        others
    }

    /// `lines` without what a colleague had written on the PR before the task that names this PR was
    /// made: its text came from that. "照 Judith 说的改" was done, and a red card said for 13 minutes
    /// that nobody was on her review (real Claude, 12/26).
    pub(super) fn without_its_reason(
        &self,
        task: Option<&Task>,
        lines: Vec<String>,
    ) -> Vec<String> {
        let Some(task) = task else {
            return lines;
        };
        let known = |l: &String| self.is_its_reason(task, l);
        lines.into_iter().filter(|l| !known(l)).collect()
    }

    fn is_its_reason(&self, task: &Task, line: &str) -> bool {
        let words = WORDS_OF.iter().find_map(|w| line.split_once(w));
        let Some(who) = words.and_then(|(_, rest)| rest.split_whitespace().next()) else {
            return false;
        };
        let Some((key, _)) = prs_in(line).into_iter().next() else {
            return false;
        };
        let text = format!("{}\n{}", task.title, task.brief);
        let made = ms_from_iso(&task.created_at);
        if !names(&text, &key) || made.is_none() {
            return false;
        }
        let theirs: Vec<Option<i64>> = (self.snapshots(line).iter())
            .filter_map(|s| s.get("comments")?.as_array().cloned())
            .flatten()
            .filter(|c| c.get("author").and_then(Value::as_str) == Some(who))
            .map(|c| c.get("at").and_then(Value::as_str).and_then(ms_from_iso))
            .collect();
        // One without a time may be the new one.
        !theirs.is_empty() && theirs.iter().all(|at| at.is_some() && *at < made)
    }

    fn quoll_runs(&self) -> bool {
        let live = RunListParams {
            live: Some(true),
            ..RunListParams::default()
        };
        let runs = self.store.query(|c| c.run_list(&live));
        runs.is_ok_and(|l| l.items.iter().any(|r| r.role == RunRole::Captain))
    }

    /// Whether `line` tells of a comment under the login that the source reads GitHub with.
    fn is_by_them(&self, line: &str) -> bool {
        let who = line
            .split_once(": new comment by @")
            .or_else(|| line.split_once(": new review by @"))
            .and_then(|(_, rest)| rest.split_whitespace().next());
        who.is_some_and(|who| {
            let viewer = |s: &Value| s.get("viewer").and_then(Value::as_str) == Some(who);
            self.snapshots(line).iter().any(viewer)
        })
    }

    /// How the PR `line` is about stands, as each source last saw it.
    pub(super) fn seen(&self, line: &str) -> Vec<PrStatus> {
        let all = self.snapshots(line);
        all.iter().filter_map(pr_status_of).collect()
    }

    fn snapshots(&self, line: &str) -> Vec<Value> {
        let Some((key, _)) = prs_in(line).into_iter().next() else {
            return Vec::new();
        };
        let found = self.store.query(|c| {
            let mut found = Vec::new();
            for source in c.source_list()? {
                let items = c.source_items(&source.id)?;
                found.extend(items.get(&key).map(|i| i.snapshot.clone()));
            }
            Ok(found)
        });
        found.unwrap_or_default()
    }
}

/// Whether `text` names the PR `key` (`owner/repo#7`), by its address or its number.
fn names(text: &str, key: &str) -> bool {
    let Some((_, number)) = key.rsplit_once('#') else {
        return false;
    };
    prs_in(text).iter().any(|(k, _)| k == key)
        || text.split('#').skip(1).any(|t| {
            t.strip_prefix(number)
                .is_some_and(|rest| !rest.starts_with(|c: char| c.is_ascii_digit()))
        })
}

fn left_behind(line: &str, head: &str) -> bool {
    line.split_once(CI_FAILED)
        .and_then(|(_, rest)| rest.split_whitespace().next())
        .is_some_and(|sha| !head.starts_with(sha))
}

fn news_of(lines: &[String]) -> String {
    let news: Vec<&str> = lines
        .iter()
        .map(|l| {
            [HANDLING, LEADING, LEADER_TOO]
                .iter()
                .find_map(|orders| l.split_once(orders))
                .map_or(l.as_str(), |(news, _)| news)
        })
        .collect();
    news.join("\n")
}

fn whose(task: Option<&Task>) -> String {
    task.map_or_else(String::new, |t| format!(" of \"{}\"", t.title))
}

fn for_quoll(task: Option<&Task>, lines: &[String]) -> String {
    format!(
        "{}\nThe person wrote this on GitHub themselves, and the agent{} ended before it heard it. Read it first (`capi captain read-pr <url>`). {WHAT_TO_DO}",
        news_of(lines),
        whose(task)
    )
}

/// What the person reads when no agent can be told: the news, without the agent's orders.
pub(super) fn card(task: Option<&Task>, lines: &[String]) -> String {
    format!("{}\nThe agent{}{NOBODY}", news_of(lines), whose(task))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_task_names_a_pr_by_number_or_address() {
        for text in ["按评审改 #1", "https://github.com/a/b/pull/1", "#1"] {
            assert!(names(text, "a/b#1"), "{text}");
        }
        for text in ["#12", "改 1 处", "https://github.com/a/c/pull/1", ""] {
            assert!(!names(text, "a/b#1"), "{text}");
        }
    }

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
