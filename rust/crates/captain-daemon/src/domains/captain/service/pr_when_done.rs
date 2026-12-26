//! "做完不用问我，直接合并", kept for a task before it had a PR (`pr_promised.rs`; Luke 12/25: it holds for
//! that task only). Here: whether anything the person said since is against it, and whether the PR is
//! what they meant: done and checked, GitHub's checks green, no conflict, and no commit in it that
//! the check did not see. Where any of it is in doubt, a card asks as always.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;

use captain_core::domains::captain::CaptainHistoryParams;
use captain_core::domains::wiki::{Artifact, ArtifactListParams};
use captain_core::{
    Ask, AskListParams, AskState, CaptainMessage, Core, Task, TaskIntent, TaskNode, VerdictResult,
};
use captain_protocol::{CaptainError, ErrorCode};
use serde::Deserialize;

use super::Captain;
use super::pr::{Given, conflict, gh, spoken, squeezed};
use super::pr_list::LOOK_BACK;
use super::pr_promised::Kept;
use super::pr_when_ready::HOLDS;
use crate::domains::captain::pr_words::{Action, holds_up, is_named, is_of_others, takes_back};
use crate::domains::git::ship::recheck::pending;
use crate::domains::sources::pr_checks::{has_checks, is_over};
use crate::domains::text::clip;
use crate::run_control::short_id;

/// How many of their later messages the agent is shown, and how much of each.
const SINCE: usize = 8;
const SINCE_CHARS: usize = 200;

/// Such words, and the task whose PR they are for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Standing {
    /// The message that says it.
    pub message: String,
    pub words: String,
    /// What they wrote since: no list of words knows every way to say "not yet".
    since: Vec<String>,
    /// Of those, what may hold it up. The PR is not merged while there is any.
    pub against: Vec<String>,
    /// The task that has the PR, and the top one it belongs to.
    task: String,
    pub root: String,
}

impl Standing {
    /// What the PR is judged by is the check of its task (`ready_for`), not when they said it.
    pub(super) fn given(&self) -> Given {
        Given {
            source: self.message.clone(),
            at: 0,
            solves: false,
            condition: None,
            wish: None,
        }
    }
}

/// How the task of such words stands.
pub(super) struct AtCheck {
    pub done: bool,
    passed: bool,
    /// Something was merged into its PR since the check.
    pub unchecked: bool,
    pub repo: Option<String>,
}

pub(super) fn at_check(c: &Core, s: &Standing) -> Result<AtCheck, CaptainError> {
    let last = |id: &str| -> Result<Option<VerdictResult>, CaptainError> {
        Ok(c.verdict_list(id)?.first().map(|v| v.result))
    };
    let is_done = |id: &str| -> Result<bool, CaptainError> {
        Ok(c.task_get(id)?.task.task.intent == TaskIntent::Done)
    };
    let of = [last(&s.task)?, last(&s.root)?];
    let pass = Some(VerdictResult::Pass);
    Ok(AtCheck {
        done: is_done(&s.root)? && is_done(&s.task)?,
        passed: of.contains(&pass) && of.iter().all(|v| v.is_none() || *v == pass),
        unchecked: pending(c, &s.root)?,
        repo: c.worktree_for_task(&s.task)?.map(|w| w.repo),
    })
}

/// Quoll's cards that the person answered.
pub(super) fn answered(c: &Core) -> Result<Vec<Ask>, CaptainError> {
    c.ask_all(&AskListParams {
        state: Some(AskState::Answered),
        route_to: Some("user".into()),
        ..AskListParams::default()
    })
}

/// What the person said since `kept` that may want the merge of `root`'s PR at `url` held up.
pub(super) fn against(
    c: &Core,
    root: &Task,
    kept: &Kept,
    url: &str,
    items: &[CaptainMessage],
    cards: &[Ask],
) -> Result<Vec<String>, CaptainError> {
    let waived = |w: &str| kept.not_about.contains(&squeezed(w));
    let mut found: Vec<String> = (items.iter())
        .filter(|m| m.created_at > kept.at && spoken(m, items) && !waived(&m.body))
        .filter_map(|m| {
            // The question around an answer is Quoll's own text.
            let card = cards.iter().find(|a| {
                let start = format!("Answer to your question {}:", short_id(&a.id));
                m.body.starts_with(&start)
            });
            match card {
                Some(a) if is_of_others(&a.body, url) => None,
                Some(a) => a.answer.clone(),
                None => Some(m.body.clone()),
            }
        })
        .filter(|w| holds_up(w))
        .collect();
    // Comments on the task and answers to its agents: when they were said is not known.
    let typed: BTreeSet<&str> = items.iter().map(|m| m.body.as_str()).collect();
    // The approved text of a task counts as theirs there, and may well be about merging something.
    let nodes = c.task_nodes()?;
    let texts: BTreeSet<String> = (nodes.values())
        .map(|n| format!("{}\n{}", n.task.brief, n.task.acceptance))
        .collect();
    found.extend((c.persons_words(&root.id)?.into_iter()).filter(|w| {
        !typed.contains(w.as_str()) && !texts.contains(w) && !waived(w) && holds_up(w)
    }));
    // A card on this PR that they answered with anything but "merge".
    let refused = cards.iter().filter(|a| {
        let answer = a.answer.as_deref().unwrap_or_default();
        a.answered_at.as_ref() > Some(&kept.at)
            && a.id != kept.source
            && is_named(&a.body, url)
            && takes_back(answer, Action::Merge)
    });
    found.extend(refused.filter_map(|a| a.answer.clone()));
    Ok(found)
}

pub(super) fn root_of<'a>(nodes: &'a BTreeMap<&str, &TaskNode>, id: &str) -> Option<&'a Task> {
    let mut at = &nodes.get(id)?.task;
    // A loop in bad data must end.
    for _ in 0..64 {
        let Some(up) = &at.parent_id else {
            return Some(at);
        };
        at = &nodes.get(up.as_str())?.task;
    }
    None
}

/// Whether the PR at `url` is for something they asked for later, added to the same top task: it was
/// begun when another PR of that task already stood. "做完直接合" was not said of it, yet the news told
/// the chat agent to merge it (real Claude, 12/26). `tree` has the PRs of the top task, `begun` is
/// when the task of this one was made.
fn is_later_wish(tree: &[Artifact], url: &str, begun: &str) -> bool {
    let ours = || tree.iter().filter(|a| a.created_by == "system");
    let Some(this) = ours().find(|a| a.ref_ == url) else {
        return false;
    };
    ours().filter(|a| a.ref_ != url).any(|a| {
        let since = if a.task_id == this.task_id {
            &this.created_at
        } else {
            begun
        };
        a.created_at.as_str() < since
    })
}

/// What was promised about the PR at `url`, which Quoll opened for a task.
pub(super) fn standing(
    c: &Core,
    url: &str,
    promised: &HashMap<String, Kept>,
) -> Result<Option<Standing>, CaptainError> {
    if promised.is_empty() {
        return Ok(None);
    }
    let prs = c.artifact_list(&ArtifactListParams {
        kind: Some("pr".into()),
        ..ArtifactListParams::default()
    })?;
    let of_it: BTreeSet<&str> = (prs.iter())
        .filter(|a| a.created_by == "system" && a.ref_ == url)
        .map(|a| a.task_id.as_str())
        .collect();
    let [task] = of_it.into_iter().collect::<Vec<_>>()[..] else {
        return Ok(None);
    };
    let all = c.task_nodes()?;
    let nodes: BTreeMap<&str, &TaskNode> = all.values().map(|n| (n.task.id.as_str(), n)).collect();
    let Some(root) = root_of(&nodes, task) else {
        return Ok(None);
    };
    let Some(kept) = promised.get(&root.id).filter(|k| !k.off) else {
        return Ok(None);
    };
    let tree = c.artifact_list(&ArtifactListParams {
        root_id: Some(root.id.clone()),
        kind: Some("pr".into()),
        ..ArtifactListParams::default()
    })?;
    let begun = nodes.get(task).map(|n| n.task.created_at.as_str());
    if is_later_wish(&tree, url, begun.unwrap_or_default()) {
        return Ok(None);
    }
    let page = c.captain_history(&CaptainHistoryParams {
        limit: Some(LOOK_BACK),
        cursor: None,
    })?;
    // What they said since is not all there to look at.
    let whole = i64::try_from(page.items.len()).is_ok_and(|n| n < LOOK_BACK);
    if !whole && page.items.first().is_some_and(|m| m.created_at > kept.at) {
        return Ok(None);
    }
    let since = (page.items.iter())
        .filter(|m| m.created_at > kept.at && spoken(m, &page.items))
        .map(|m| m.body.clone())
        .collect();
    Ok(Some(Standing {
        message: kept.source.clone(),
        words: kept.words.clone(),
        since,
        against: against(c, root, kept, url, &page.items, &answered(c)?)?,
        task: task.to_owned(),
        root: root.id.clone(),
    }))
}

/// Their newest words since the order, for the agent to judge: a card when they hold it up.
fn since(words: &[String]) -> String {
    if words.is_empty() {
        return String::new();
    }
    let newest = words.iter().rev().take(SINCE).rev();
    let lines: Vec<String> = newest
        .map(|w| w.split_whitespace().collect::<Vec<_>>().join(" "))
        .map(|w| format!("- {}", clip(&w, SINCE_CHARS)))
        .collect();
    format!(
        "\nBut read what they wrote since. When any of it, in whatever words, wants this looked at first, held, merged by themselves or not merged, do not merge: ask on a card.\n{}\n",
        lines.join("\n")
    )
}

/// GitHub's word on one check: of its own kind, or a commit status.
#[derive(Debug, Deserialize)]
struct Check {
    conclusion: Option<String>,
    state: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Now {
    head_ref_oid: String,
    #[serde(default)]
    mergeable: String,
    #[serde(default)]
    review_decision: Option<String>,
    #[serde(default)]
    status_check_rollup: Option<Vec<Check>>,
}

/// Why the PR is not to be merged yet as GitHub has it. `ci`: its repository has checks.
fn not_yet(now: &Now, ci: bool) -> Option<&'static str> {
    let checks = now.status_check_rollup.as_deref().unwrap_or_default();
    let word = |c: &Check| {
        let said = c.conclusion.as_deref().filter(|w| !w.is_empty());
        said.or(c.state.as_deref()).unwrap_or_default().to_owned()
    };
    let is = |c: &Check, words: &[&str]| words.contains(&word(c).as_str());
    let good = |c: &Check| is(c, &["SUCCESS", "NEUTRAL", "SKIPPED"]);
    if now.mergeable == "CONFLICTING" {
        Some("it has conflicts, which Quoll sees to")
    } else if now.review_decision.as_deref() == Some("CHANGES_REQUESTED") {
        Some("a reviewer asked for changes")
    } else if checks.iter().any(|c| is(c, &["", "PENDING", "EXPECTED"]))
        || (ci && checks.is_empty())
    {
        Some("its checks still run")
    } else if !checks.iter().all(good) {
        Some("its checks failed")
    } else {
        None
    }
}

impl Captain {
    /// The person's words that ask to merge the PR at `url` when its task is done.
    pub(super) fn when_done(&self, url: &str) -> Result<Option<Standing>, CaptainError> {
        let promised = self.merge_promises.all();
        self.store.query(|c| standing(c, url, &promised))
    }

    /// Refuses to merge the PR at `url` for such words until its task is done and checked, and
    /// GitHub has nothing against it.
    pub(super) async fn ready_for(
        &self,
        s: &Standing,
        url: &str,
        head: &str,
    ) -> Result<(), CaptainError> {
        let wait = |why: &str| {
            self.merge_later(url, &s.root);
            Err(conflict(format!("not merged yet: {why}. {HOLDS}")))
        };
        let AtCheck {
            done,
            passed,
            unchecked,
            repo,
        } = self.store.query(|c| at_check(c, s))?;
        if !done || unchecked {
            return wait("its task is not done and checked");
        }
        let (Some(repo), true) = (repo, passed) else {
            return Err(CaptainError::new(
                ErrorCode::Forbidden,
                "Not done: the task did not pass its check, and the person's words are for one that did. Ask them on a card",
            ));
        };
        let fields = "headRefOid,mergeable,reviewDecision,statusCheckRollup";
        let out = gh(&["pr", "view", url, "--json", fields]).await?;
        let now: Now = serde_json::from_str(&out.stdout).map_err(|_| {
            CaptainError::new(ErrorCode::Internal, "GitHub's answer could not be read")
        })?;
        if let Some(why) = not_yet(&now, has_checks(Path::new(&repo))) {
            return wait(why);
        }
        let worktrees = self.done_news.worktrees();
        let ours = match worktrees {
            Some(w) => w.is_tip(Path::new(&repo), &s.task, &now.head_ref_oid).await,
            None => false,
        };
        if !ours || now.head_ref_oid != head {
            return Err(CaptainError::new(
                ErrorCode::Forbidden,
                "Not done: the PR is at another commit than the one that was checked. Ask the person on a card",
            ));
        }
        Ok(())
    }

    /// What the news that a finished task is done also says, when its PRs are to be merged now.
    pub(super) fn to_merge(&self, task_id: &str) -> Result<String, CaptainError> {
        let promised = self.merge_promises.all();
        let found = self.store.query(|c| {
            if c.task_get(task_id)?.task.task.parent_id.is_some() {
                return Ok(Vec::new());
            }
            let prs = c.artifact_list(&ArtifactListParams {
                root_id: Some(task_id.to_owned()),
                kind: Some("pr".into()),
                ..ArtifactListParams::default()
            })?;
            let mut found = Vec::new();
            for a in prs.iter().filter(|a| a.created_by == "system") {
                // Merged already: said again when a later wish was done, it read as an order for the
                // PR of that one (real Claude, 12/26).
                if is_over(c, &a.ref_)? {
                    continue;
                }
                found.extend(standing(c, &a.ref_, &promised)?.map(|s| (a.ref_.clone(), s)));
            }
            Ok(found)
        })?;
        let Some((_, said)) = found.first() else {
            return Ok(String::new());
        };
        if let Some(later) = said.against.first() {
            return Ok(format!(
                "\nThe person said to merge it when it is done, and wrote since: \"{}\". If that is about this task, or may be, ask on a card. Only when it is plainly about something else, run `capi captain merge-when-done {task_id} --not-about '<those words>'`, and it says what to do.",
                clip(&squeezed(later), SINCE_CHARS)
            ));
        }
        let since = since(&said.since);
        let words = said.words.replace('\'', "'\\''");
        let runs: Vec<String> = (found.iter().rev())
            .map(|(url, _)| format!("capi captain pr merge {url} --words '{words}'"))
            .collect();
        Ok(format!(
            "\nThe person said to merge it when it is done, without asking them. So do not ask and do not list it as waiting for them, whatever else stands here.{since} Once its checks have passed, run:\n{}",
            runs.join("\n")
        ))
    }
}

#[cfg(test)]
#[path = "pr_when_done_tests.rs"]
mod tests;
