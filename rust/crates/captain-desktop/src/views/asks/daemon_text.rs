//! The cards the daemon writes about its own trouble (a task it could not start, a merge conflict,
//! a refused host…), said to the person. The daemon's text is English, names runs and tasks by id
//! and ends in `capi` commands, because agents and `capi ask list` read it too; on a card that
//! left the person with nothing to press (12/22). Each shape here gets a heading, a sentence in
//! the app's language and what a button can do about it. An ask no shape fits shows as written.
//!
//! The markers are the daemon's own words: the tests read its source, so rewording one
//! there fails here instead of quietly bringing the raw English back.

mod access;
mod checkout;
mod machine;
mod other_agents;
mod prs;
mod runs;
mod standing;
mod start;
mod stray;
mod theirs;
mod unanswered;
mod undelivered;
mod unfinished;
mod work;

pub use standing::GO_ON;
pub(super) use start::cause;
pub use stray::stray;
pub use unanswered::to_send_again;
pub use work::{KEEPS_TRYING, RETRY, command, deliver};

use crate::store::model::Ask;
use crate::views::problem;

/// What a button on such a card does, besides leaving it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Next {
    /// Start the task again, as its worker or its tree's leader.
    Start {
        leader: bool,
    },
    /// Let the agent that ended go on in its own conversation.
    Resume,
    Verify,
    /// Deliver the finished work again: the answer [`work::RETRY`].
    Deliver,
    /// Deliver work that no check passed, as the ask offers it.
    Offer,
    /// One of the answers the ask offers, or one typed.
    Choose,
    OpenTask,
    /// Drafts are approved there, read first.
    OpenPlan,
    /// The daemon waits for "yes"; anything else declines.
    YesNo,
    /// An allow or a deny, which the card has anyway.
    Decide,
    /// Captain waits until the card is closed.
    GoOn,
    /// Nothing: the card is for reading.
    Read,
    /// Messages to Captain, for the person to send once more.
    SendAgain,
    /// Sign in there.
    Connectors,
    /// Only the agent's terminal can answer it.
    Terminal,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Said {
    pub label: &'static str,
    pub text: String,
    pub next: Next,
}

/// `s` between `from` and `to`; to the end without `to`.
fn between<'a>(s: &'a str, from: &str, to: &str) -> Option<&'a str> {
    let rest = s.split_once(from)?.1;
    Some(rest.split_once(to).map_or(rest, |(a, _)| a).trim())
}

/// A reason in one line: git and gh answer in several, with blank ones between.
fn reason(s: &str) -> String {
    if let Some(known) = problem::in_text(s) {
        return known.trim_end_matches('.').to_owned();
    }
    let lines: Vec<&str> = s.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    lines.join(" ").trim_end_matches('.').to_owned()
}

/// The card's words, or `None` when the ask is not one of the daemon's shapes.
#[must_use]
pub fn said(a: &Ask) -> Option<Said> {
    // Cards from before the product was renamed are still open after the upgrade.
    let body = captain_protocol::renamed(&a.body);
    let b = &*body;
    if a.kind == "permission" {
        return runs::waits_in_terminal(b).or_else(|| access::permission(a));
    }
    if let Some(other) = other_agents::other_agents(b) {
        return Some(other);
    }
    // First: some start like the shapes in `work`.
    standing::standing(b)
        .or_else(|| unanswered::unanswered(&a.body))
        .or_else(|| prs::prs(b))
        .or_else(|| work::work(b))
        .or_else(|| runs::runs(b))
        .or_else(|| machine::machine(b))
        .or_else(|| access::yes_or_no(b))
}

/// As Markdown draws it best: a command is code, and what follows a list stands apart from it.
/// Without the blank line it was indented under the last point and read as part of it (12/23).
#[must_use]
pub fn laid_out(text: &str) -> String {
    let mut out = String::new();
    let (mut list, mut code) = (false, false);
    for line in text.lines() {
        let point = !code && line.starts_with("- ");
        if list && !point && !line.is_empty() {
            out.push('\n');
        }
        list = point;
        code ^= line.starts_with("```");
        let command = ["git ", "ln -s ", "rm "]
            .iter()
            .any(|c| line.starts_with(c));
        if !code && command && !line.contains('`') {
            out.extend(["`", line, "`\n"]);
        } else {
            out.push_str(line);
            out.push('\n');
        }
    }
    out.truncate(out.trim_end().len());
    out
}

#[allow(clippy::unnecessary_wraps)] // every shape ends in it
fn some(label: &'static str, text: String, next: Next) -> Option<Said> {
    Some(Said { label, text, next })
}

#[cfg(test)]
mod tests {
    use super::{laid_out, said};
    use crate::store::model::Ask;

    /// Cards that were open when the product was renamed.
    #[test]
    fn a_card_with_the_old_name_is_known() {
        let ask = |body: &str| Ask {
            kind: "stuck".into(),
            body: body.into(),
            ..Ask::default()
        };
        let old = "Captain could not verify \"Fix Captain\": disk full. Nobody is checking the task now. Once that is fixed, verify it again.";
        assert_eq!(
            said(&ask(old)),
            said(&ask(&old.replacen("Captain", "Quoll", 1)))
        );
        assert!(said(&ask(old)).is_some());
        // The person's own words stay theirs.
        let old = "Captain stopped unexpectedly and could not go on. Write to it to start it again. It may not have answered or handled:\n\n1. The person: What is Captain?";
        let s = said(&ask(old)).unwrap();
        assert!(s.text.contains("What is Captain?"), "{}", s.text);
    }

    #[test]
    fn a_list_ends_and_a_command_is_code() {
        assert_eq!(
            laid_out("Conflicts:\n- a.rs\n- b.rs\nMerge it:\ngit -C /w merge x"),
            "Conflicts:\n- a.rs\n- b.rs\n\nMerge it:\n`git -C /w merge x`"
        );
        assert_eq!(laid_out("Run:\nrm /w/a"), "Run:\n`rm /w/a`");
        let output = "Failed:\n```\n- a\ngit status\n```";
        assert_eq!(laid_out(output), output);
    }
}

#[cfg(test)]
#[path = "daemon_text/kit_tests.rs"]
pub(super) mod testkit;
