//! github-pr (§14.2): one GraphQL query for the person's open PRs plus any PR the config names or
//! the source already follows, through the person's own `gh` login. Changes are domain events
//! (`pr.ci_failed`, `pr.commented`…) keyed so each is reported once per head sha or comment.
//!
//! Snapshots are stored as JSON in the DB and must read the same as the ones TS wrote, so
//! [`PrItem`] keeps the TS field names and order.

use std::collections::{BTreeSet, HashSet};

use captain_core::PrMoved;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use super::known::Before;
use super::{Change, GhOutput, Polled};

/// The source's `config`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Config {
    /// Follow every open PR the gh user authored (the old PR Watcher's scope).
    #[serde(default = "yes")]
    pub mine: bool,
    /// More PRs to follow, as `owner/repo#12`.
    #[serde(default)]
    pub prs: Vec<String>,
    /// Logins trusted besides the gh user and those who can push (§22.4), e.g. bots.
    #[serde(default)]
    pub trusted_logins: Vec<String>,
}

const fn yes() -> bool {
    true
}

impl Config {
    /// Parses and checks a source's config; the error names the bad field.
    pub fn parse(v: &Value) -> Result<Self, String> {
        let c: Self = serde_json::from_value(v.clone()).map_err(|e| e.to_string())?;
        if let Some(bad) = c.prs.iter().find(|r| split_ref(r).is_none()) {
            return Err(format!("prs: {bad}: expected owner/repo#number"));
        }
        Ok(c)
    }
}

const TRUSTED_ASSOCIATIONS: [&str; 3] = ["OWNER", "MEMBER", "COLLABORATOR"];

/// Belongs to the repository, which does not say that they can push to it.
pub(super) fn may_only_read(association: &str) -> bool {
    matches!(association, "MEMBER" | "COLLABORATOR")
}

/// A comment on a line of the code, as part of a review.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InlineComment {
    pub path: String,
    /// None when the line is no longer in the diff, or the comment is on the whole file.
    pub line: Option<u64>,
    pub body: String,
    /// An answer in a thread that was already there.
    pub reply: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<u64>,
    /// The comment that thread began with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrComment {
    pub id: String,
    /// `comment` or `review`.
    pub kind: String,
    pub author: String,
    pub association: String,
    /// A review: its author can push, by GitHub's own word. A comment: its author belongs to the
    /// repository; whether they can push is asked when it is new, see [`super::writers`].
    pub trusted: bool,
    pub url: String,
    pub body: String,
    /// When others could see it: a review may have been written long before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
    /// Reviews only: `APPROVED`, `CHANGES_REQUESTED`, `COMMENTED`…
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    /// Reviews only: its comments on the code.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub inline: Vec<InlineComment>,
}

impl PrComment {
    /// Whether it says anything. A review with no text and no comments on the code is only a
    /// verdict, which `reviewDecision` covers. GitHub also makes a review of every answer in a
    /// thread: one by the gh login itself is an agent answering its reviewer, not news for it.
    fn says_something(&self, viewer: &str) -> bool {
        self.kind != "review"
            || !self.body.trim().is_empty()
            || self
                .inline
                .iter()
                .any(|c| !c.reply || self.author != viewer)
    }

    fn approves(&self) -> bool {
        self.state.as_deref() == Some("APPROVED")
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrItem {
    pub repo: String,
    pub number: u64,
    pub url: String,
    /// Untrusted (written by the PR author); never put in a summary.
    pub title: String,
    pub author: String,
    /// The gh login that polled: comments by it are the person's (or their agents') own.
    pub viewer: String,
    /// OPEN, MERGED or CLOSED.
    pub state: String,
    pub draft: bool,
    pub head_ref: String,
    /// The branch it goes into; empty in what was stored before 12/24.
    #[serde(default)]
    pub base_ref: String,
    pub head_sha: String,
    /// The commit the merge made on `base_ref`.
    #[serde(default)]
    pub merge_commit: Option<String>,
    pub mergeable: String,
    pub review_decision: Option<String>,
    pub checks: Option<String>,
    pub comments: Vec<PrComment>,
}

impl PrItem {
    #[must_use]
    pub fn key(&self) -> String {
        format!("{}#{}", self.repo, self.number)
    }
}

fn is_name(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .all(|c| c.is_alphanumeric() || c == '_' || c == '.' || c == '-')
}

/// `owner/repo#12` → (owner, repo, 12).
#[must_use]
pub fn split_ref(r: &str) -> Option<(&str, &str, u64)> {
    let (repo, num) = r.split_once('#')?;
    let (owner, name) = repo.split_once('/')?;
    if !is_name(owner)
        || !is_name(name)
        || num.is_empty()
        || !num.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    Some((owner, name, num.parse().ok()?))
}

const PR_FIELDS: &str = "
  number url title state isDraft headRefName baseRefName headRefOid mergeable reviewDecision
  mergeCommit { oid }
  author { login }
  repository { nameWithOwner }
  commits(last: 1) { nodes { commit { statusCheckRollup { state } } } }
  comments(last: 20) { nodes { databaseId url body createdAt authorAssociation author { login } } }
  reviews(last: 20) { nodes { databaseId url body state authorAssociation author { login }
    authorCanPushToRepository submittedAt comments(first: 10) { nodes { databaseId path line body replyTo { databaseId } } } } }";

/// The exact query shape the source sends (the fake gh in test/fake-gh parses it).
#[must_use]
pub fn build_query(refs: &[String], mine: bool) -> String {
    let mut parts = vec![format!(
        "viewer {{ login{} }}",
        if mine {
            " pullRequests(states: OPEN, first: 50, orderBy: {field: UPDATED_AT, direction: DESC}) { nodes { ...PR } }"
        } else {
            ""
        }
    )];
    for (i, r) in refs.iter().enumerate() {
        let Some((owner, name, n)) = split_ref(r) else {
            continue;
        };
        parts.push(format!(
            "p{i}: repository(owner: {}, name: {}) {{ pullRequest(number: {n}) {{ ...PR }} }}",
            Value::from(owner),
            Value::from(name)
        ));
    }
    format!(
        "query {{ {} }}\nfragment PR on PullRequest {{{PR_FIELDS} }}",
        parts.join(" ")
    )
}

// GraphQL nodes are read leniently, as the TS zod schemas did with `.catch`: a missing or odd
// field gets its default instead of dropping the PR.

pub(super) fn str_or(v: &Value, key: &str, default: &str) -> String {
    v.get(key)
        .and_then(Value::as_str)
        .unwrap_or(default)
        .to_owned()
}

fn login(v: &Value) -> String {
    v.get("author")
        .and_then(|a| a.get("login"))
        .and_then(Value::as_str)
        .unwrap_or("ghost")
        .to_owned()
}

fn nodes<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    v.get(key)
        .and_then(|c| c.get("nodes"))
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}

fn inline_comment(v: &Value) -> InlineComment {
    InlineComment {
        path: str_or(v, "path", ""),
        line: v.get("line").and_then(Value::as_u64),
        body: str_or(v, "body", ""),
        reply: v.get("replyTo").is_some_and(|r| !r.is_null()),
        id: v.get("databaseId").and_then(Value::as_u64),
        thread: v.pointer("/replyTo/databaseId").and_then(Value::as_u64),
    }
}

fn to_item(node: &Value, viewer: &str, trusted_logins: &HashSet<&str>) -> Option<PrItem> {
    let number = node.get("number")?.as_u64()?;
    let url = node.get("url")?.as_str()?.to_owned();
    let state = node.get("state")?.as_str()?;
    if !["OPEN", "MERGED", "CLOSED"].contains(&state) {
        return None;
    }
    let repo = node
        .get("repository")?
        .get("nameWithOwner")?
        .as_str()?
        .to_owned();
    let named = |author: &str| author == viewer || trusted_logins.contains(author);
    let mut comments = Vec::new();
    for (key, kind) in [("comments", "comment"), ("reviews", "review")] {
        for c in nodes(node, key) {
            let Some(id) = c.get("databaseId").and_then(Value::as_u64) else {
                continue;
            };
            let state = c.get("state").and_then(Value::as_str);
            // The login's own review it has not submitted yet: nobody else can see it, and it
            // keeps its id when it is submitted, so reporting it now would hide it then.
            if state == Some("PENDING") {
                continue;
            }
            let author = login(c);
            let association = str_or(c, "authorAssociation", "NONE");
            comments.push(PrComment {
                id: id.to_string(),
                kind: kind.to_owned(),
                trusted: named(&author)
                    || if kind == "review" {
                        c.get("authorCanPushToRepository") == Some(&Value::Bool(true))
                    } else {
                        TRUSTED_ASSOCIATIONS.contains(&association.as_str())
                    },
                author,
                association,
                url: str_or(c, "url", ""),
                body: str_or(c, "body", ""),
                at: ["submittedAt", "createdAt"]
                    .iter()
                    .find_map(|k| c.get(*k)?.as_str().map(str::to_owned)),
                state: if kind == "review" {
                    state.map(str::to_owned)
                } else {
                    None
                },
                inline: nodes(c, "comments").iter().map(inline_comment).collect(),
            });
        }
    }
    Some(PrItem {
        repo,
        number,
        url,
        title: str_or(node, "title", ""),
        author: login(node),
        viewer: viewer.to_owned(),
        state: state.to_owned(),
        draft: node
            .get("isDraft")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        head_ref: str_or(node, "headRefName", ""),
        base_ref: str_or(node, "baseRefName", ""),
        head_sha: str_or(node, "headRefOid", ""),
        merge_commit: node
            .pointer("/mergeCommit/oid")
            .and_then(Value::as_str)
            .map(str::to_owned),
        mergeable: str_or(node, "mergeable", "UNKNOWN"),
        review_decision: node
            .get("reviewDecision")
            .and_then(Value::as_str)
            .map(str::to_owned),
        checks: nodes(node, "commits")
            .first()
            .and_then(|n| n.get("commit"))
            .and_then(|c| c.get("statusCheckRollup"))
            .and_then(|s| s.get("state"))
            .and_then(Value::as_str)
            .map(str::to_owned),
        comments,
    })
}

/// The PRs to ask for besides the person's own: configured ones, and any this source saw open
/// last time (a merged PR drops out of "my open PRs" but must still report that it merged).
#[must_use]
pub fn refs_to_follow(cfg: &Config, previous: &[(String, Value)]) -> Vec<String> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    let followed = previous
        .iter()
        .filter(|(_, snap)| snap.get("state").and_then(Value::as_str) == Some("OPEN"))
        .map(|(k, _)| k.clone());
    for r in cfg.prs.iter().cloned().chain(followed) {
        if seen.insert(r.clone()) {
            out.push(r);
        }
    }
    out
}

/// `gh api graphql --input -` with the query as its stdin.
#[must_use]
pub fn gh_request(cfg: &Config, refs: &[String]) -> (Vec<String>, String) {
    let query = build_query(refs, cfg.mine);
    (
        ["api", "graphql", "--input", "-"]
            .map(str::to_owned)
            .to_vec(),
        json!({ "query": query }).to_string(),
    )
}

/// What one `gh api graphql` answered.
#[derive(Debug, PartialEq)]
pub struct Answer {
    /// The PRs it returned, keyed `owner/repo#12`.
    pub items: Vec<Polled>,
    /// PRs asked for by name that GitHub refused this time without saying they are gone (an
    /// expired SSO login, a timeout): nothing is known about them, so their state must stay.
    pub refused: Vec<String>,
    /// PRs asked for by name that did not come back, and why.
    pub missing: Vec<(String, String)>,
    /// PRs asked for by name that came back with another one: their repository was renamed.
    pub moved: Vec<PrMoved>,
    /// GitHub's messages about the parts it left out.
    pub errors: Vec<String>,
}

/// The errors of a GraphQL answer about the top-level field `alias`.
fn errors_at<'a>(errors: &'a [Value], alias: &'a str) -> impl Iterator<Item = &'a Value> {
    errors
        .iter()
        .filter(move |e| e.pointer("/path/0").and_then(Value::as_str) == Some(alias))
}

/// The PRs that came back with another name than the one they were asked for by.
fn moved(data: &Map<String, Value>, refs: &[String]) -> Vec<PrMoved> {
    let now = |i: usize| {
        let pr = data.get(&format!("p{i}"))?.get("pullRequest")?;
        let repo = pr.pointer("/repository/nameWithOwner")?.as_str()?;
        Some(format!("{repo}#{}", pr.get("number")?.as_u64()?))
    };
    (refs.iter().enumerate())
        .filter_map(|(i, from)| {
            let to = now(i).filter(|to| to != from)?;
            let from = from.clone();
            Some(PrMoved { from, to })
        })
        .collect()
}

/// `refs` are the PRs the query named, in its order.
pub fn parse_response(out: &GhOutput, cfg: &Config, refs: &[String]) -> Result<Answer, String> {
    let shape = || {
        if out.code == 0 {
            return "unexpected GraphQL response shape".to_owned();
        }
        let err: String = out.stderr.trim().chars().take(300).collect();
        format!("gh api graphql failed ({}): {err}", out.code)
    };
    // gh exits 1 when any part of the answer is an error, and still prints the rest: one deleted
    // repository must not hide what happened to every other PR.
    let v: Value = serde_json::from_str(&out.stdout).map_err(|_| shape())?;
    let data = v.get("data").and_then(Value::as_object).ok_or_else(shape)?;
    let viewer = data
        .get("viewer")
        .and_then(|x| x.get("login"))
        .and_then(Value::as_str)
        .ok_or_else(shape)?;
    let errors: &[Value] = v
        .get("errors")
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice);
    let messages: Vec<String> = errors
        .iter()
        .filter_map(|e| e.get("message").and_then(Value::as_str))
        .map(str::to_owned)
        .collect();
    let listed = data["viewer"]
        .get("pullRequests")
        .is_some_and(|p| !p.is_null());
    // Nothing came back but the viewer: every named PR failed (a typo'd repo, no access).
    if !errors.is_empty() && !listed && data.iter().all(|(k, v)| k == "viewer" || v.is_null()) {
        let msg: String = messages.join("; ").chars().take(300).collect();
        return Err(format!("GraphQL: {msg}"));
    }
    let refused = refs
        .iter()
        .enumerate()
        .filter(|(i, _)| {
            let alias = format!("p{i}");
            let mut why = errors_at(errors, &alias).peekable();
            why.peek().is_some()
                && !why.any(|e| e.get("type").and_then(Value::as_str) == Some("NOT_FOUND"))
        })
        .map(|(_, r)| r.clone())
        .collect();
    let trusted: HashSet<&str> = cfg.trusted_logins.iter().map(String::as_str).collect();
    let mut found: Vec<&Value> = nodes(&data["viewer"], "pullRequests").iter().collect();
    for (k, v) in data {
        if k != "viewer"
            && let Some(pr) = v.get("pullRequest").filter(|p| !p.is_null())
        {
            found.push(pr);
        }
    }
    let mut items: Vec<Polled> = Vec::new();
    for n in found {
        let Some(item) = to_item(n, viewer, &trusted) else {
            continue;
        };
        let key = item.key();
        let snapshot = serde_json::to_value(&item).map_err(|e| e.to_string())?;
        // A PR in both "mine" and the named list: the later one wins, in the first one's place.
        if let Some(p) = items.iter_mut().find(|p| p.key == key) {
            p.item = snapshot;
        } else {
            items.push(Polled {
                key,
                item: snapshot,
                version: None,
            });
        }
    }
    let moved = moved(data, refs);
    let missing = refs
        .iter()
        .enumerate()
        .filter(|(_, r)| !items.iter().any(|p| p.key == **r))
        .filter(|(_, r)| !moved.iter().any(|m| m.from == **r))
        .map(|(i, r)| {
            let alias = format!("p{i}");
            let why = errors_at(errors, &alias)
                .find_map(|e| e.get("message").and_then(Value::as_str))
                .unwrap_or("GitHub answered nothing about it");
            // Often another account than the one that can see the repository.
            (r.clone(), format!("{why} (gh is signed in as {viewer})"))
        })
        .collect();
    Ok(Answer {
        items,
        refused,
        missing,
        moved,
        errors: messages,
    })
}

fn short(sha: &str) -> &str {
    sha.get(..7).unwrap_or(sha)
}

/// Changes for one item. One list of facts in TS order; splitting it would only scatter the order.
#[must_use]
#[allow(clippy::too_many_lines)]
pub fn diff(before: &Before, next: &PrItem) -> Vec<Change> {
    let old = |c: &PrComment| before.is_history(c);
    let at = next.key();
    let mut changes = Vec::new();
    let mut add =
        |kind: &str, key: String, summary: String, old: bool, extra: Map<String, Value>| {
            let mut data = Map::new();
            data.insert("repo".into(), next.repo.clone().into());
            data.insert("number".into(), next.number.into());
            data.insert("url".into(), next.url.clone().into());
            data.insert("sha".into(), next.head_sha.clone().into());
            // headRef lets a `captain/<task>` branch's PR attach to its task (#105).
            data.insert("headRef".into(), next.head_ref.clone().into());
            data.insert("trusted".into(), true.into());
            data.extend(extra);
            changes.push(Change {
                kind: kind.to_owned(),
                observation_key: key,
                summary: format!("PR {at}: {summary}"),
                data,
                old,
            });
        };
    let none = Map::new;
    if !before.seen && next.state == "OPEN" {
        add("pr.opened", "opened".into(), "opened".into(), false, none());
    }
    let sha = &next.head_sha;
    match next.checks.as_deref() {
        Some("FAILURE" | "ERROR") => add(
            "pr.ci_failed",
            before.ci_key("ci_failed", sha),
            format!("CI failed on {}", short(sha)),
            false,
            none(),
        ),
        Some("SUCCESS") => add(
            "pr.ci_passed",
            before.ci_key("ci_passed", sha),
            format!("CI passed on {}", short(sha)),
            false,
            none(),
        ),
        _ => {}
    }
    if next.mergeable == "CONFLICTING" {
        add(
            "pr.conflict",
            format!("conflict@{sha}"),
            "conflicts with its base".into(),
            false,
            none(),
        );
    }
    let last_review = |state: &str| {
        next.comments
            .iter()
            .rev()
            .find(|c| c.kind == "review" && c.state.as_deref() == Some(state))
    };
    let by = |c: Option<&PrComment>| c.map_or(String::new(), |c| format!(" by @{}", c.author));
    match next.review_decision.as_deref() {
        Some("CHANGES_REQUESTED") => {
            let last = last_review("CHANGES_REQUESTED");
            let mut extra = Map::new();
            // Out of the comments read, nobody can say who wrote it: that is no trust.
            extra.insert("trusted".into(), last.is_some_and(|l| l.trusted).into());
            extra.insert(
                "reviewId".into(),
                last.map_or(Value::Null, |l| l.id.clone().into()),
            );
            extra.insert(
                "author".into(),
                last.map_or(Value::Null, |l| l.author.clone().into()),
            );
            add(
                "pr.changes_requested",
                format!("changes_requested@{}", last.map_or(sha, |l| &l.id)),
                format!("changes requested{}", by(last)),
                last.is_some_and(old),
                extra,
            );
        }
        Some("APPROVED") => {
            // Keyed by the approving review, so a later push doesn't announce it again.
            let last = last_review("APPROVED");
            add(
                "pr.approved",
                format!("approved@{}", last.map_or(sha, |l| &l.id)),
                format!("approved{}", by(last)),
                last.is_some_and(old),
                none(),
            );
        }
        // GitHub gives no decision where the repository requires no review. An approval with words is
        // told below.
        None => {
            let decides = |c: &&PrComment| {
                matches!(c.state.as_deref(), Some("APPROVED" | "CHANGES_REQUESTED"))
            };
            let last = next.comments.iter().rev().find(decides);
            if let Some(c) = last.filter(|c| c.approves() && !c.says_something(&next.viewer)) {
                add(
                    "pr.approved",
                    format!("approved@{}", c.id),
                    format!("approved by @{}", c.author),
                    old(c) || before.comments.contains(&(c.kind.clone(), c.id.clone())),
                    none(),
                );
            }
        }
        _ => {}
    }
    for c in &next.comments {
        if !c.says_something(&next.viewer) {
            continue;
        }
        let mut extra = Map::new();
        // A member may only be able to read the repository: not trusted until GitHub says more.
        let sure = c.kind == "review" || c.author == next.viewer || !may_only_read(&c.association);
        extra.insert("trusted".into(), (c.trusted && sure).into());
        extra.insert("author".into(), c.author.clone().into());
        extra.insert("association".into(), c.association.clone().into());
        extra.insert("commentId".into(), c.id.clone().into());
        extra.insert("commentUrl".into(), c.url.clone().into());
        extra.insert("self".into(), (c.author == next.viewer).into());
        if c.approves() {
            extra.insert("approves".into(), true.into());
        }
        // One that asks for something at a place in the code is work for its agent like any review.
        let summary = if c.approves() && c.inline.is_empty() {
            format!("approved by @{} with a comment", c.author)
        } else {
            format!("new {} by @{}", c.kind, c.author)
        };
        add(
            "pr.commented",
            format!("{}@{}", c.kind, c.id),
            summary,
            // Shown by the last poll and still not reported: an older Captain chose not to.
            old(c) || before.comments.contains(&(c.kind.clone(), c.id.clone())),
            extra,
        );
    }
    match next.state.as_str() {
        "MERGED" => add("pr.merged", "merged".into(), "merged".into(), false, none()),
        "CLOSED" => add(
            "pr.closed",
            before.closed_key(),
            "closed without merging".into(),
            false,
            none(),
        ),
        _ => {}
    }
    changes
}

#[cfg(test)]
mod tests;
