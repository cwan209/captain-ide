//! News for an agent that ended before it heard. The person got the agent's own orders as a red
//! card ("You are handling this … Fix it now"), about a CI run that a newer commit had already made
//! moot (real Claude, 12/23).

use captain_core::{Task, TaskIntent};

use super::Subscriptions;
use crate::domains::git::ship::auto_pr;
use crate::domains::workspace_config::PullRequestMode;

/// Ends the news in a line to an agent; what follows are its orders.
pub(super) const HANDLING: &str = ". You are handling this;";
/// How GitHub's source words it (`github_pr`), before the short commit.
const CI_FAILED: &str = ": CI failed on ";

impl Subscriptions {
    /// `lines` without failed CI of a commit that handed-over work has left behind: CI of the newer
    /// one is news of its own.
    pub(super) async fn still_true(&self, task: Option<&Task>, lines: &[String]) -> Vec<String> {
        let handed_over = task.filter(|t| {
            matches!(t.intent, TaskIntent::Verify | TaskIntent::Done)
                // Else nobody pushes the newer commit.
                && auto_pr(&self.rt.config) != PullRequestMode::Off
        });
        let (Some(task), Some(head_of)) = (handed_over, &self.head_of) else {
            return lines.to_vec();
        };
        if !lines.iter().any(|l| l.contains(CI_FAILED)) {
            return lines.to_vec();
        }
        let Some(head) = head_of(task.id.clone()).await else {
            return lines.to_vec();
        };
        let now = lines.iter().filter(|l| !left_behind(l, &head));
        now.cloned().collect()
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
        .map(|l| l.split_once(HANDLING).map_or(l.as_str(), |(news, _)| news))
        .collect();
    let whose = task.map_or_else(String::new, |t| format!(" of \"{}\"", t.title));
    format!(
        "{}\nThe agent{whose} ended before it heard this, and nobody is on it.",
        news.join("\n")
    )
}
