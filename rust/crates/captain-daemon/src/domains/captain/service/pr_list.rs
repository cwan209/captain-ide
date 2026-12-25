//! The PRs that wait for the person stand in one chat message that is sent anew when something in it
//! changes, in place of the last one. While somebody merged four stacked PRs one by one, twelve
//! messages came in twelve minutes, "do not merge #8 yet" three times (real Claude, 12/24).

use std::collections::{BTreeSet, HashMap};
use std::path::Path;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use captain_core::domains::captain::CaptainHistoryParams;
use captain_core::domains::wiki::ArtifactListParams;
use captain_core::{CaptainMessage, CaptainMessageKind, Core, Origin};
use captain_protocol::{CaptainError, ErrorCode};
use serde_json::{Value, json};

use super::Captain;
use crate::clock::ms_from_iso;
use crate::domains::captain::chat::ChatRow;
use crate::domains::sources::pr_checks::last_seen;
use crate::domains::sources::pr_status::{NO_CHECKS, PrStatus};
use crate::domains::sources::service::Sources;
use crate::domains::subscriptions::pr_links::prs_in;
use crate::domains::subscriptions::service::{Observed, fence};
use crate::domains::verify::in_flight::InFlightFile;

/// Starts the history row that names a list and the one it replaces, `-` for none:
/// `pr-list <new> <old>`. The desktop hides the old one (`views/captain/chat.rs`).
const PR_LIST: &str = "pr-list ";

/// How many rows back the last list is looked for. Every command Quoll ran is a row too, so an
/// afternoon is well over a thousand.
const LOOK_BACK: i64 = 5000;

/// The person merges several one after the other; the list is sent anew once.
const QUIET_MS: i64 = 15_000;
const AT_MOST_MS: i64 = 60_000;
/// How long a list waits for GitHub's word on its PRs.
const LOOK: Duration = Duration::from_secs(8);
const AT_HAND_MS: i64 = 2 * 3_600_000;

/// The list that stands in the chat now.
fn standing(items: &[CaptainMessage]) -> Option<&CaptainMessage> {
    let id = items
        .iter()
        .rev()
        .filter(|m| m.kind == CaptainMessageKind::Event)
        .find_map(|m| m.body.strip_prefix(PR_LIST)?.split(' ').next())?;
    items.iter().find(|m| m.id == id)
}

fn last_list(c: &Core) -> Result<Option<CaptainMessage>, CaptainError> {
    let page = c.captain_history(&CaptainHistoryParams {
        limit: Some(LOOK_BACK),
        cursor: None,
    })?;
    Ok(standing(&page.items).cloned())
}

/// Whether a list names the PR `key` (`owner/repo#7`): by its address, or by its number. Next to an
/// address the number is that one's: another repository may have a #7 too.
fn names(list: &str, key: &str) -> bool {
    let Some((repo, n)) = key.rsplit_once('#') else {
        return false;
    };
    let has = |name: &str| {
        list.match_indices(name).any(|(at, _)| {
            let after = list.get(at + name.len()..).and_then(|s| s.chars().next());
            !after.is_some_and(|c| c.is_ascii_digit())
        })
    };
    let address = format!("/pull/{n}");
    if has(&address) {
        has(&format!("/{repo}{address}"))
    } else {
        has(&format!("#{n}"))
    }
}

/// The PRs of tasks, each once.
fn prs_of_tasks(c: &Core) -> Result<Vec<String>, CaptainError> {
    let all = c.artifact_list(&ArtifactListParams {
        kind: Some("pr".into()),
        ..ArtifactListParams::default()
    })?;
    let mut keys: Vec<String> = all
        .iter()
        .flat_map(|a| prs_in(&a.ref_))
        .map(|(key, _)| key)
        .collect();
    keys.sort();
    keys.dedup();
    Ok(keys)
}

/// Those that `list` names.
fn prs_named(c: &Core, list: &str) -> Result<Vec<String>, CaptainError> {
    let mut keys = prs_of_tasks(c)?;
    keys.retain(|key| names(list, key));
    Ok(keys)
}

/// The PRs of a list that is fresh enough for the person to be at it: they are looked at more
/// often, so that the list follows what they merge.
pub(in crate::domains) fn prs_at_hand(c: &Core, now_ms: i64) -> Result<Vec<String>, CaptainError> {
    let fresh =
        |m: &CaptainMessage| ms_from_iso(&m.created_at).is_some_and(|at| now_ms - at < AT_HAND_MS);
    match last_list(c)?.filter(fresh) {
        Some(list) => prs_named(c, &list.body),
        None => Ok(Vec::new()),
    }
}

/// How a PR stands, for the chat agent.
fn how(pr: &PrStatus) -> &'static str {
    match (
        pr.state.as_str(),
        pr.mergeable.as_str(),
        pr.checks.as_deref(),
    ) {
        ("MERGED", ..) => "is merged",
        ("CLOSED", ..) => "is closed without merging",
        (_, "CONFLICTING", _) => "has conflicts, so it cannot be merged yet; Quoll sees to them",
        (.., Some("SUCCESS")) => "its checks passed",
        (.., Some("FAILURE" | "ERROR")) => "its checks failed, so it is not to be merged yet",
        (.., Some(_)) => "its checks still run",
        (.., None) => NO_CHECKS,
    }
}

/// Who approved the open PR `key` last, and their words, fenced; `None` when nobody did.
fn approval(c: &Core, key: &str) -> Result<Option<String>, CaptainError> {
    if last_seen(c, key)?.is_none_or(|pr| pr.state != "OPEN") {
        return Ok(None);
    }
    for source in c.source_list()? {
        let Some(item) = c.source_items(&source.id)?.remove(key) else {
            continue;
        };
        let of = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_owned();
        let comments = item.snapshot.get("comments").and_then(Value::as_array);
        let decides = |v: &&Value| ["APPROVED", "CHANGES_REQUESTED"].contains(&&*of(v, "state"));
        let Some(last) = comments.and_then(|all| all.iter().rev().find(decides)) else {
            continue;
        };
        if of(last, "state") != "APPROVED" {
            return Ok(None);
        }
        let (who, words) = (of(last, "author"), of(last, "body"));
        let words = if words.trim().is_empty() {
            String::new()
        } else {
            format!(
                ", saying:\n{}",
                fence(&format!("GitHub @{who}"), &words, 1200)
            )
        };
        return Ok(Some(format!("- {key}: by @{who}{words}")));
    }
    Ok(None)
}

/// What the chat agent reads when PRs of its list were merged, closed or approved on GitHub; `None`
/// when it names none of them. It called three merged PRs ready to merge for eight minutes, and
/// never said that a fourth had conflicts; another list went on waiting for a reviewer who had
/// approved (both real Claude, 12/25).
fn moved_on(c: &Core, moved: &[String]) -> Result<Option<String>, CaptainError> {
    let list = last_list(c)?.map_or_else(String::new, |m| m.body);
    let (mut gone, mut approved) = (Vec::new(), Vec::new());
    // No card tells the person what a reviewer wrote with an approval, so Quoll hears it either way.
    let mut beside = Vec::new();
    let ours = prs_of_tasks(c)?;
    for key in moved {
        if !names(&list, key) {
            let line = approval(c, key)?.filter(|l| l.contains('\n') && ours.contains(key));
            beside.extend(line);
            continue;
        }
        match approval(c, key)? {
            Some(line) => approved.push(line),
            None if last_seen(c, key)?.is_some_and(|pr| pr.state == "OPEN") => {}
            None => gone.push(key.as_str()),
        }
    }
    let beside = (!beside.is_empty()).then(|| {
        format!(
            "Approved on GitHub, not in your list of PRs:\n{}\nWhere the reviewer still asks for something, tell the person in one line. Otherwise say nothing about it.",
            beside.join("\n")
        )
    });
    let mut news = Vec::new();
    if !gone.is_empty() {
        news.push(format!(
            "Merged or closed on GitHub since your list of PRs: {}.",
            gone.join(", ")
        ));
    }
    if !approved.is_empty() {
        news.push(format!(
            "Approved on GitHub since your list of PRs:\n{}\nWhere the reviewer still asks for something, say so in the list.",
            approved.join("\n")
        ));
    }
    if news.is_empty() {
        return Ok(beside);
    }
    news.extend(beside);
    let mut left = Vec::new();
    for key in prs_named(c, &list)? {
        if gone.contains(&key.as_str()) {
            continue;
        }
        // No source read it yet, or GitHub did not answer: that is not "closed".
        let Some(pr) = last_seen(c, &key)? else {
            left.push(format!(
                "- {key}: not read yet; look at it before you say how it is"
            ));
            continue;
        };
        if pr.state != "OPEN" {
            continue;
        }
        left.push(format!("- {key}: {}", how(&pr)));
    }
    let left = if left.is_empty() {
        "None of the others in it is open.".to_owned()
    } else {
        format!(
            "Those of it that are open, as GitHub had them last:\n{}",
            left.join("\n")
        )
    };
    Ok(Some(format!(
        "{}\n{left}\nBring the list up to date now (`capi captain say --pr-list`), with what holds now and without what is merged or closed. No other step.",
        news.join("\n")
    )))
}

/// PRs that ended on GitHub or were approved there, and when, until the person has been through with them. On disk: after
/// a restart meanwhile the list called them ready to merge for good (exploratory round 123, 12/25).
#[derive(Debug)]
pub(super) struct Ended {
    keys: InFlightFile<i64>,
    sources: OnceLock<Arc<Sources>>,
}

impl Ended {
    pub(super) fn new(home: &Path) -> Self {
        let keys = InFlightFile::named(home, "captain-ended-prs.json");
        keys.load();
        Self {
            keys,
            sources: OnceLock::new(),
        }
    }
}

/// Those to tell of now: nothing more came for a while, or the first has waited long enough.
fn due(ended: &HashMap<String, i64>, now_ms: i64) -> Vec<String> {
    let (first, last) = (ended.values().min(), ended.values().max());
    let ripe = last.is_some_and(|at| now_ms - at >= QUIET_MS)
        || first.is_some_and(|at| now_ms - at >= AT_MOST_MS);
    if !ripe {
        return Vec::new();
    }
    let mut keys: Vec<String> = ended.keys().cloned().collect();
    keys.sort();
    keys
}

impl Captain {
    pub fn plug_sources(&self, sources: &Arc<Sources>) {
        let _ = self.ended_prs.sources.set(Arc::clone(sources));
    }

    /// The PRs of `list` that stand otherwise on GitHub than when Quoll wrote it, each with how.
    /// Nineteen seconds after a merge a new list said that the merged two can be merged, and
    /// another named a conflict that was solved (real Claude, 12/25). A GitHub that does not answer
    /// in time holds up no list.
    async fn moved_meanwhile(&self, list: &str) -> Result<Vec<String>, CaptainError> {
        let Some(sources) = self.ended_prs.sources.get() else {
            return Ok(Vec::new());
        };
        let mut open = Vec::new();
        let mut ask = BTreeSet::new();
        for key in self.store.query(|c| prs_named(c, list))? {
            let seen = sources.pr(&key)?;
            if let Some(status) = seen.status.filter(|s| s.state == "OPEN") {
                ask.extend(seen.source);
                open.push((key, how(&status)));
            }
        }
        let looks = async {
            for source in &ask {
                if let Err(e) = sources.poll(source, false).await {
                    tracing::warn!(source, error = %e, "a list of PRs goes out as last seen");
                }
            }
        };
        let _ = tokio::time::timeout(LOOK, looks).await;
        let mut moved = Vec::new();
        for (key, was) in open {
            let now = sources.pr(&key)?.status.map(|s| how(&s));
            if let Some(now) = now.filter(|now| *now != was) {
                moved.push(format!("- {key}: {now}"));
            }
        }
        Ok(moved)
    }

    /// A `source.observed` event.
    pub(super) fn pr_seen(&self, event: &Value) {
        let Some(o) = Observed::of_event(event) else {
            return;
        };
        let approves = o.change.data.get("approves") == Some(&Value::Bool(true));
        if approves || matches!(&*o.change.kind, "pr.merged" | "pr.closed" | "pr.approved") {
            self.ended_prs.keys.set(&o.item_key, self.rt.clock.now_ms());
        }
    }

    pub(super) async fn say_list_moved(&self) {
        if self.live().is_none() {
            return;
        }
        let ended = self.ended_prs.keys.all();
        let gone = due(&ended, self.rt.clock.now_ms());
        if gone.is_empty() {
            return;
        }
        match self.store.query(|c| moved_on(c, &gone)) {
            Ok(Some(text)) => self.notify(Origin::Agent, &text).await,
            Ok(None) => {}
            Err(e) => {
                tracing::warn!(error = %e, "Quoll does not hear yet that its list of PRs is old");
                return;
            }
        }
        // Not one that ended again while Quoll was told.
        self.ended_prs
            .keys
            .update(|m| m.retain(|key, at| ended.get(key) != Some(at)));
    }

    /// `capi captain say --pr-list`. The same words again are no news: nothing moves in the chat.
    pub async fn say_pr_list(&self, caller_run: &str, text: &str) -> Result<Value, CaptainError> {
        let last = self.store.query(last_list)?;
        if let Some(same) = last.as_ref().filter(|m| m.body.trim() == text.trim()) {
            return Ok(json!({ "message": same }));
        }
        let moved = self.moved_meanwhile(text).await?;
        if !moved.is_empty() {
            return Err(CaptainError::new(
                ErrorCode::Validation,
                format!(
                    "Not sent: GitHub has news of PRs in this list:\n{}\nIf the list says otherwise, correct it. Then send it again.",
                    moved.join("\n")
                ),
            ));
        }
        let said = self.say(caller_run, text)?;
        let of = |key: &str| said["message"][key].as_str().unwrap_or_default().to_owned();
        self.record_logged(
            caller_run,
            &ChatRow {
                turn_id: of("turnId"),
                origin: Origin::CaptainSay,
                kind: CaptainMessageKind::Event,
                body: format!(
                    "{PR_LIST}{} {}",
                    of("id"),
                    last.as_ref().map_or("-", |m| m.id.as_str())
                ),
                ok: None,
            },
        );
        Ok(said)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_names_a_pr_by_number_or_address() {
        let list = "1. [#7 登录](https://github.com/a/b/pull/7) 可以合\n2. #12，等 #7";
        assert!(names(list, "a/b#7") && names(list, "a/b#12"));
        assert!(!names(list, "a/b#1") && !names(list, "a/b#2"));
        assert!(names("https://github.com/a/b/pull/3.", "a/b#3"));
        assert!(!names("https://github.com/a/b/pull/34", "a/b#3"));
        // Another repository's PR of the same number is not in it.
        assert!(!names(list, "c/d#7") && !names(list, "b/b#7"));
    }

    #[test]
    fn several_merges_in_a_row_are_one_message() {
        let ended = |two| HashMap::from([("a/b#1".to_owned(), 0), ("a/b#2".to_owned(), two)]);
        assert!(due(&HashMap::new(), 20_000).is_empty());
        assert!(due(&ended(10_000), 20_000).is_empty());
        assert_eq!(due(&ended(10_000), 25_000), ["a/b#1", "a/b#2"]);
        // Somebody who goes on and on is told in between.
        assert_eq!(due(&ended(59_000), AT_MOST_MS).len(), 2);
    }
}
