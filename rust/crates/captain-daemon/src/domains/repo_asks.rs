//! The Needs-you ask for a `repo` an agent wanted outside the workspace (Luke 12/19). It is a
//! permission ask the daemon writes for the person, not for a waiting run: Allow sets the repo as
//! the person, Deny leaves the task alone. Its body carries what Allow applies.

use std::path::Path;

use captain_core::{Ask, AskKind};
use captain_protocol::Role;

use crate::caller::Caller;
use crate::run_control::short_id;

const LEAD: &str = "Repository outside the workspace:";
const BY: &str = "Asked by: ";
const REPO: &str = "Repository: ";

/// What an allowed ask applies, and whom to tell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoAsk {
    pub task_id: String,
    pub repo: String,
    /// The asking caller's actor: `captain` or `run:<id>`.
    pub by: String,
}

fn who(caller: &Caller) -> String {
    let run = caller
        .run
        .as_ref()
        .map_or_else(String::new, |r| format!(" (run {})", short_id(&r.id)));
    match caller.kind {
        Role::Captain => "Quoll".to_owned(),
        Role::Leader => format!("A leader{run}"),
        Role::Worker => format!("A worker{run}"),
        Role::Verifier => format!("A verifier{run}"),
        _ => caller.actor.clone(),
    }
}

#[must_use]
pub fn body(caller: &Caller, task_id: &str, title: &str, repo: &Path, workspace: &Path) -> String {
    [
        format!(
            "{LEAD} {} wants task {} \"{title}\" to work in {}, which is not under the workspace ({}).",
            who(caller),
            short_id(task_id),
            repo.display(),
            workspace.display()
        ),
        "Git runs in that repository as you once the tree starts, its hooks and filters too. Allow sets it; Deny leaves the task as it is.".to_owned(),
        String::new(),
        format!("{BY}{}", caller.actor),
        format!("{REPO}{}", repo.display()),
    ]
    .join("\n")
}

/// The ask when it is one of these: the daemon's own, for no run, in the shape [`body`] writes.
#[must_use]
pub fn parse(ask: &Ask) -> Option<RepoAsk> {
    if ask.kind != AskKind::Permission
        || ask.author != "system"
        || ask.run_id.is_some()
        || !ask.body.starts_with(LEAD)
    {
        return None;
    }
    let mut lines = ask.body.lines().rev();
    let repo = lines.next()?.strip_prefix(REPO)?.to_owned();
    let by = lines.next()?.strip_prefix(BY)?.to_owned();
    Some(RepoAsk {
        task_id: ask.task_id.clone()?,
        repo,
        by,
    })
}

#[cfg(test)]
mod tests {
    use captain_core::AskState;

    use super::*;
    use crate::caller::CallerRun;

    #[test]
    fn body_round_trips() {
        let caller = Caller {
            token: None,
            actor: "run:r_1".into(),
            kind: Role::Leader,
            run: Some(CallerRun {
                id: "r_1".into(),
                role: Role::Leader,
                task_id: None,
                trial_id: None,
            }),
        };
        let body = body(&caller, "t_1", "x", Path::new("/tmp/a b"), Path::new("/ws"));
        let mut ask = Ask {
            goes_on_with: None,
            reason: None,
            options: Vec::new(),
            id: "a_1".into(),
            task_id: Some("t_1".into()),
            run_id: None,
            kind: AskKind::Permission,
            route_to: "user".into(),
            author: "system".into(),
            body,
            answer: None,
            decision_wiki_id: None,
            state: AskState::Open,
            created_at: String::new(),
            answered_at: None,
            closed_by: None,
            close_reason: None,
        };
        assert_eq!(
            parse(&ask),
            Some(RepoAsk {
                task_id: "t_1".into(),
                repo: "/tmp/a b".into(),
                by: "run:r_1".into(),
            })
        );
        // Only the daemon writes these: the same text from an agent is just text.
        ask.author = "captain".into();
        assert_eq!(parse(&ask), None);
    }
}
