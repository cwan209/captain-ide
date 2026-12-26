//! The PRs that wait for the person stand in one chat message that is sent anew when something in it
//! changes, in place of the last one. While somebody merged four stacked PRs one by one, twelve
//! messages came in twelve minutes, "do not merge #8 yet" three times (real Claude, 12/24).

use std::collections::{BTreeSet, HashMap};
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use captain_core::domains::captain::CaptainHistoryParams;
use captain_core::domains::wiki::ArtifactListParams;
use captain_core::{CaptainMessage, CaptainMessageKind, Core, Origin};
use captain_protocol::{CaptainError, ErrorCode};
use serde_json::{Value, json};

use super::Captain;
use super::pr_awaited::{asked_for, is_awaited};
use crate::clock::ms_from_iso;
use crate::domains::captain::chat::ChatRow;
use crate::domains::sources::pr_checks::last_seen;
use crate::domains::sources::pr_status::{NO_CHECKS, PrStatus, wrote};
use crate::domains::sources::service::Sources;
use crate::domains::subscriptions::answered::waiting_on;
use crate::domains::subscriptions::pr_links::prs_in;
use crate::domains::subscriptions::service::{Observed, fence};
use crate::domains::verify::in_flight::InFlightFile;
use crate::own_lock;

/// Starts the history row that names a list and the one it replaces, `-` for none:
/// `pr-list <new> <old>`. The desktop hides the old one (`views/captain/chat.rs`).
pub(super) const PR_LIST: &str = "pr-list ";

/// How many rows back the last list is looked for. Every command Quoll ran is a row too, so an
/// afternoon is well over a thousand.
pub(super) const LOOK_BACK: i64 = 5000;

/// The person merges several one after the other; the list is sent anew once.
const QUIET_MS: i64 = 15_000;
const AT_MOST_MS: i64 = 60_000;
/// How long a list waits for GitHub's word on its PRs.
const LOOK: Duration = Duration::from_secs(8);
pub(super) const AT_HAND_MS: i64 = 2 * 3_600_000;

const MERGED: &str = "is merged";
pub(super) const PASSED: &str = "its checks passed";
const CLOSED: &str = "is closed without merging";

/// What GitHub can say of a PR that makes the words of a list wrong, and how the PR stands then for
/// good: a source forgets some PRs once they ended.
const MOVES: [(&str, Option<&str>); 5] = [
    ("pr.merged", Some(MERGED)),
    ("pr.closed", Some(CLOSED)),
    ("pr.conflict", None),
    ("pr.ci_failed", None),
    ("pr.ci_passed", None),
];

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

/// Whether `list` calls the person with this login by it, or by a name it begins with: Tom for
/// `tomreyes`.
fn speaks_of(list: &str, login: &str) -> bool {
    let login = login.to_lowercase();
    list.to_lowercase()
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '-'))
        .any(|word| word.len() >= 3 && login.starts_with(word))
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

/// Whether the list that stands in the chat names the PR `key`: what happens to it there reaches
/// the person in that list.
pub(in crate::domains) fn is_listed(c: &Core, key: &str) -> Result<bool, CaptainError> {
    Ok(last_list(c)?.is_some_and(|list| names(&list.body, key)))
}

/// Those that `list` names.
pub(super) fn prs_named(c: &Core, list: &str) -> Result<Vec<String>, CaptainError> {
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
pub(super) fn how(pr: &PrStatus) -> &'static str {
    match (
        pr.state.as_str(),
        pr.mergeable.as_str(),
        pr.checks.as_deref(),
    ) {
        ("MERGED", ..) => MERGED,
        ("CLOSED", ..) => CLOSED,
        (_, "CONFLICTING", _) => "has conflicts, so it cannot be merged yet; Quoll sees to them",
        (.., Some("SUCCESS")) => PASSED,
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
/// approved (both real Claude, 12/25). `passed`: when the checks of a PR passed.
fn moved_on(
    c: &Core,
    moved: &[String],
    passed: &HashMap<String, i64>,
) -> Result<Option<String>, CaptainError> {
    let sent = last_list(c)?;
    let list = sent.as_ref().map_or("", |m| m.body.as_str());
    let (mut gone, mut approved) = (Vec::new(), Vec::new());
    // No card tells the person what a reviewer wrote with an approval, so Quoll hears it either way.
    let mut beside = Vec::new();
    let ours = prs_of_tasks(c)?;
    for key in moved {
        if !names(list, key) {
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
    // A new list says it anyway.
    if let (true, Some(sent)) = (news.is_empty(), &sent) {
        for (key, at) in passed.iter().filter(|(key, _)| names(list, key)) {
            if is_awaited(c, sent, key, *at)? {
                news.push(format!(
                    "The checks of {key} have passed since your list of PRs, and nothing else in it could be merged."
                ));
            }
        }
    }
    if news.is_empty() {
        return Ok(beside);
    }
    news.extend(beside);
    let mut left = Vec::new();
    for key in prs_named(c, list)? {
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
    // They had just said that #4 stays open, and got the list again for its checks and once more for
    // its approval (real Claude, 12/26). One that names a merged PR as open is wrong, so it goes.
    let quiet = if gone.is_empty() {
        "Would the person now read or do something else than after your last list? If it says the same, or they have put off or refused what is possible now, write nothing at all: no list and no line. Otherwise bring"
    } else {
        "Bring"
    };
    Ok(Some(format!(
        "{}\n{left}\n{quiet} the list up to date now (`capi captain say --pr-list`), with what holds now and without what is merged or closed. No other step.",
        news.join("\n")
    )))
}

/// PRs that ended on GitHub or were approved there, and when, until the person has been through with them. On disk: after
/// a restart meanwhile the list called them ready to merge for good (exploratory round 123, 12/25).
#[derive(Debug)]
pub(super) struct Ended {
    keys: InFlightFile<i64>,
    /// Those whose checks passed or failed, or that ended before.
    passed: InFlightFile<i64>,
    sources: OnceLock<Arc<Sources>>,
    news: Mutex<News>,
}

/// News of PRs that came by itself, for a list being written: the look right before it is sent
/// finds nothing new then.
#[derive(Debug, Default)]
struct News {
    /// When each PR moved last, and how it ended.
    at: HashMap<String, (i64, Option<&'static str>)>,
    /// What a refused list was told of each PR, and in which turn: it is not refused for that again.
    told: HashMap<String, (String, &'static str)>,
    /// The same for who wrote on it.
    wrote: HashMap<String, (String, String)>,
}

/// When the turn began that a list is written in.
fn began(c: &Core, turn: &str) -> Result<Option<i64>, CaptainError> {
    let page = c.captain_history(&CaptainHistoryParams {
        limit: Some(LOOK_BACK),
        cursor: None,
    })?;
    let first = page.items.iter().filter(|m| m.turn_id == turn);
    Ok(first.filter_map(|m| ms_from_iso(&m.created_at)).min())
}

impl Ended {
    pub(super) fn new(home: &Path) -> Self {
        let keys = InFlightFile::named(home, "captain-ended-prs.json");
        keys.load();
        let passed = InFlightFile::named(home, "captain-passed-prs.json");
        passed.load();
        Self {
            keys,
            passed,
            sources: OnceLock::new(),
            news: Mutex::default(),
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
    /// another named a conflict that was solved (real Claude, 12/25). News that came while Quoll was
    /// at the list counts too. A GitHub that does not answer in time holds up no list.
    async fn moved_meanwhile(&self, list: &str) -> Result<Vec<String>, CaptainError> {
        let Some(sources) = self.ended_prs.sources.get() else {
            return Ok(Vec::new());
        };
        let mut open = Vec::new();
        let mut ask = BTreeSet::new();
        let turn = self.lock().chat.say_turn();
        let (named, began) = self
            .store
            .query(|c| Ok((prs_named(c, list)?, began(c, &turn)?)))?;
        let mut came = self.came_since(&named, began);
        for key in named {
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
        let mut now = Vec::new();
        for (key, was) in open {
            if let Some(status) = sources.pr(&key)?.status {
                let how = how(&status);
                if how != was {
                    came.retain(|(k, _)| *k != key);
                    now.push((key, how));
                }
            }
        }
        for (key, ended) in came {
            let seen = sources.pr(&key)?.status.map(|s| how(&s));
            now.extend(seen.or(ended).map(|how| (key, how)));
        }
        let mut news = own_lock::lock(&self.ended_prs.news);
        now.retain(|(key, how)| news.told.get(key) != Some(&(turn.clone(), *how)));
        for (key, how) in &now {
            news.told.insert(key.clone(), (turn.clone(), *how));
        }
        Ok(now.iter().map(|(k, how)| format!("- {k}: {how}")).collect())
    }

    /// The open PRs of `list` on which somebody wrote what waits for the person, where the list does
    /// not name them. Said once in a turn: Quoll may have its reasons.
    fn left_out(&self, list: &str) -> Result<Vec<String>, CaptainError> {
        let waits = self.store.query(|c| {
            let mut waits = Vec::new();
            for key in prs_named(c, list)? {
                let mut who = waiting_on(c, &key)?;
                who.retain(|login| !speaks_of(list, login));
                if !who.is_empty() && last_seen(c, &key)?.is_some_and(|pr| pr.state == "OPEN") {
                    waits.push((key, who));
                }
            }
            Ok(waits)
        })?;
        let turn = self.lock().chat.say_turn();
        let mut news = own_lock::lock(&self.ended_prs.news);
        let mut lines = Vec::new();
        for (key, who) in waits {
            let told = (turn.clone(), who.join(" "));
            if news.wrote.insert(key.clone(), told.clone()) != Some(told) {
                lines.push(format!("- {key}: {}", wrote(&who)));
            }
        }
        Ok(lines)
    }

    /// Those of `named` that moved since the turn began, and how they ended.
    fn came_since(
        &self,
        named: &[String],
        began: Option<i64>,
    ) -> Vec<(String, Option<&'static str>)> {
        let news = own_lock::lock(&self.ended_prs.news);
        let came = |key: &String| {
            let (at, ended) = news.at.get(key)?;
            (*at >= began?).then(|| (key.clone(), *ended))
        };
        named.iter().filter_map(came).collect()
    }

    /// A `source.observed` event.
    pub(super) fn pr_seen(&self, event: &Value) {
        let Some(o) = Observed::of_event(event) else {
            return;
        };
        let (kind, now) = (o.change.kind.as_str(), self.rt.clock.now_ms());
        if let Some((_, ended)) = MOVES.iter().find(|(k, _)| *k == kind) {
            let mut news = own_lock::lock(&self.ended_prs.news);
            news.at.insert(o.item_key.clone(), (now, *ended));
        }
        let approves = o.change.data.get("approves") == Some(&Value::Bool(true));
        if approves || matches!(kind, "pr.merged" | "pr.closed" | "pr.approved") {
            self.ended_prs.keys.set(&o.item_key, now);
        }
        // They may have asked to hear of its checks: how those ended, or that nothing is left to wait for.
        if ["pr.ci_passed", "pr.ci_failed", "pr.merged", "pr.closed"].contains(&kind) {
            self.ended_prs.passed.set(&o.item_key, now);
        }
    }

    pub(super) async fn say_list_moved(&self) {
        if self.live().is_none() {
            return;
        }
        let (ended, passed) = (self.ended_prs.keys.all(), self.ended_prs.passed.all());
        let now = self.rt.clock.now_ms();
        let gone = due(&ended, now);
        // They go together: one new list says both.
        if gone.is_empty() && (!ended.is_empty() || due(&passed, now).is_empty()) {
            return;
        }
        let news = self.store.query(|c| {
            let mut asked = Vec::new();
            // Those the person asked for are told as that, not once more with the list.
            let mut rest = passed.clone();
            for (key, at) in &passed {
                if let Some(text) =
                    asked_for(c, key, *at, self.merge_green.source_of(key).as_deref())?
                {
                    rest.remove(key);
                    asked.push(text);
                }
            }
            asked.extend(moved_on(c, &gone, &rest)?);
            Ok(asked)
        });
        match news {
            Ok(texts) => {
                if !texts.is_empty() && !self.notify(Origin::Agent, &texts.join("\n\n")).await {
                    return;
                }
            }
            Err(e) => {
                tracing::warn!(error = %e, "Quoll does not hear yet that its list of PRs is old");
                return;
            }
        }
        // Not one that moved again while Quoll was told.
        for (file, told) in [
            (&self.ended_prs.keys, &ended),
            (&self.ended_prs.passed, &passed),
        ] {
            file.update(|m| m.retain(|key, at| told.get(key) != Some(at)));
        }
    }

    /// `capi captain say --pr-list`. The same words again are no news: nothing moves in the chat.
    pub async fn say_pr_list(&self, caller_run: &str, text: &str) -> Result<Value, CaptainError> {
        let last = self.store.query(last_list)?;
        if let Some(same) = last.as_ref().filter(|m| m.body.trim() == text.trim()) {
            return Ok(json!({ "message": same }));
        }
        let mut moved = self.moved_meanwhile(text).await?;
        moved.extend(self.left_out(text)?);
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
    fn a_list_speaks_of_somebody_by_login_or_first_name() {
        for list in ["Tom 问了一句", "@tomreyes asks", "等tom回复"] {
            assert!(speaks_of(list, "tomreyes"), "{list}");
        }
        assert!(!speaks_of("两个现在都可以合 to merge", "tomreyes"));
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
