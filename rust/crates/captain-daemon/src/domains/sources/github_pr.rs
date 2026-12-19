//! github-pr (§14.2): one GraphQL query for the person's open PRs plus any PR the config names or
//! the source already follows, through the person's own `gh` login. Changes are domain events
//! (`pr.ci_failed`, `pr.commented`…) keyed so each is reported once per head sha or comment.
//!
//! Snapshots are stored as JSON in the DB and must read the same as the ones TS wrote, so
//! [`PrItem`] keeps the TS field names and order.

use std::collections::{BTreeSet, HashSet};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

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
    /// Logins trusted besides the gh user and OWNER/MEMBER/COLLABORATOR (§22.4), e.g. bots.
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrComment {
    pub id: String,
    /// `comment` or `review`.
    pub kind: String,
    pub author: String,
    pub association: String,
    pub trusted: bool,
    pub url: String,
    pub body: String,
    /// Reviews only: `APPROVED`, `CHANGES_REQUESTED`, `COMMENTED`…
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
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
    pub head_sha: String,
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
  number url title state isDraft headRefName headRefOid mergeable reviewDecision
  author { login }
  repository { nameWithOwner }
  commits(last: 1) { nodes { commit { statusCheckRollup { state } } } }
  comments(last: 20) { nodes { databaseId url body authorAssociation author { login } } }
  reviews(last: 20) { nodes { databaseId url body state authorAssociation author { login } } }";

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

fn str_or(v: &Value, key: &str, default: &str) -> String {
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
    let trusted = |author: &str, assoc: &str| {
        author == viewer || TRUSTED_ASSOCIATIONS.contains(&assoc) || trusted_logins.contains(author)
    };
    let mut comments = Vec::new();
    for (key, kind) in [("comments", "comment"), ("reviews", "review")] {
        for c in nodes(node, key) {
            let Some(id) = c.get("databaseId").and_then(Value::as_u64) else {
                continue;
            };
            let author = login(c);
            let association = str_or(c, "authorAssociation", "NONE");
            comments.push(PrComment {
                id: id.to_string(),
                kind: kind.to_owned(),
                trusted: trusted(&author, &association),
                author,
                association,
                url: str_or(c, "url", ""),
                body: str_or(c, "body", ""),
                state: if kind == "review" {
                    c.get("state").and_then(Value::as_str).map(str::to_owned)
                } else {
                    None
                },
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
        head_sha: str_or(node, "headRefOid", ""),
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
pub fn gh_request(cfg: &Config, previous: &[(String, Value)]) -> (Vec<String>, String) {
    let query = build_query(&refs_to_follow(cfg, previous), cfg.mine);
    (
        ["api", "graphql", "--input", "-"]
            .map(str::to_owned)
            .to_vec(),
        json!({ "query": query }).to_string(),
    )
}

/// What one `gh api graphql` answered, as items keyed `owner/repo#12`.
pub fn parse_response(out: &GhOutput, cfg: &Config) -> Result<Vec<Polled>, String> {
    if out.code != 0 {
        let err: String = out.stderr.trim().chars().take(300).collect();
        return Err(format!("gh api graphql failed ({}): {err}", out.code));
    }
    let v: Value = serde_json::from_str(&out.stdout)
        .map_err(|_| "unexpected GraphQL response shape".to_owned())?;
    let data = v
        .get("data")
        .and_then(Value::as_object)
        .ok_or("unexpected GraphQL response shape")?;
    let viewer = data
        .get("viewer")
        .and_then(|x| x.get("login"))
        .and_then(Value::as_str)
        .ok_or("unexpected GraphQL response shape")?;
    let errors: Vec<&str> = v
        .get("errors")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|e| e.get("message").and_then(Value::as_str))
                .collect()
        })
        .unwrap_or_default();
    // Errors with nothing but the viewer: every named PR failed (a typo'd repo, no access).
    if !errors.is_empty() && data.len() <= 1 {
        let msg: String = errors.join("; ").chars().take(300).collect();
        return Err(format!("GraphQL: {msg}"));
    }
    let trusted: HashSet<&str> = cfg.trusted_logins.iter().map(String::as_str).collect();
    let mut found: Vec<&Value> = nodes(&data["viewer"], "pullRequests").iter().collect();
    for (k, v) in data {
        if k != "viewer"
            && let Some(pr) = v.get("pullRequest").filter(|p| !p.is_null())
        {
            found.push(pr);
        }
    }
    let mut out: Vec<Polled> = Vec::new();
    for n in found {
        let Some(item) = to_item(n, viewer, &trusted) else {
            continue;
        };
        let key = item.key();
        let snapshot = serde_json::to_value(&item).map_err(|e| e.to_string())?;
        // A PR in both "mine" and the named list: the later one wins, in the first one's place.
        if let Some(p) = out.iter_mut().find(|p| p.key == key) {
            p.item = snapshot;
        } else {
            out.push(Polled {
                key,
                item: snapshot,
                version: None,
            });
        }
    }
    Ok(out)
}

fn short(sha: &str) -> &str {
    sha.get(..7).unwrap_or(sha)
}

/// Changes for one item, given whether it was in the previous snapshot. One list of facts in
/// TS order; splitting it would only scatter the order.
#[must_use]
#[allow(clippy::too_many_lines)]
pub fn diff(seen_before: bool, next: &PrItem) -> Vec<Change> {
    let at = next.key();
    let mut changes = Vec::new();
    let mut add = |kind: &str, key: String, summary: String, extra: Map<String, Value>| {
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
        });
    };
    let none = Map::new;
    if !seen_before && next.state == "OPEN" {
        add("pr.opened", "opened".into(), "opened".into(), none());
    }
    let sha = &next.head_sha;
    match next.checks.as_deref() {
        Some("FAILURE" | "ERROR") => add(
            "pr.ci_failed",
            format!("ci_failed@{sha}"),
            format!("CI failed on {}", short(sha)),
            none(),
        ),
        Some("SUCCESS") => add(
            "pr.ci_passed",
            format!("ci_passed@{sha}"),
            format!("CI passed on {}", short(sha)),
            none(),
        ),
        _ => {}
    }
    if next.mergeable == "CONFLICTING" {
        add(
            "pr.conflict",
            format!("conflict@{sha}"),
            "conflicts with its base".into(),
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
            extra.insert("trusted".into(), last.is_none_or(|l| l.trusted).into());
            extra.insert(
                "author".into(),
                last.map_or(Value::Null, |l| l.author.clone().into()),
            );
            add(
                "pr.changes_requested",
                format!("changes_requested@{}", last.map_or(sha, |l| &l.id)),
                format!("changes requested{}", by(last)),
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
                none(),
            );
        }
        _ => {}
    }
    for c in &next.comments {
        // A review with no text is a verdict, covered by reviewDecision above.
        if c.kind == "review" && c.body.trim().is_empty() {
            continue;
        }
        let mut extra = Map::new();
        extra.insert("trusted".into(), c.trusted.into());
        extra.insert("author".into(), c.author.clone().into());
        extra.insert("association".into(), c.association.clone().into());
        extra.insert("commentId".into(), c.id.clone().into());
        extra.insert("commentUrl".into(), c.url.clone().into());
        extra.insert("self".into(), (c.author == next.viewer).into());
        add(
            "pr.commented",
            format!("{}@{}", c.kind, c.id),
            format!("new {} by @{}", c.kind, c.author),
            extra,
        );
    }
    match next.state.as_str() {
        "MERGED" => add("pr.merged", "merged".into(), "merged".into(), none()),
        "CLOSED" => add(
            "pr.closed",
            "closed".into(),
            "closed without merging".into(),
            none(),
        ),
        _ => {}
    }
    changes
}

#[cfg(test)]
#[allow(clippy::needless_pass_by_value)]
mod tests {
    use super::*;

    #[allow(clippy::needless_pass_by_value)]
    fn pr(extra: Value) -> Value {
        let mut base = json!({
            "number": 12, "url": "https://github.com/acme/app/pull/12", "title": "Fix it",
            "state": "OPEN", "isDraft": false, "headRefName": "captain/t_1", "headRefOid": "abcdef1234",
            "mergeable": "MERGEABLE", "reviewDecision": null, "author": {"login": "luke"},
            "repository": {"nameWithOwner": "acme/app"},
            "commits": {"nodes": [{"commit": {"statusCheckRollup": {"state": "PENDING"}}}]},
            "comments": {"nodes": []}, "reviews": {"nodes": []},
        });
        if let (Some(b), Some(e)) = (base.as_object_mut(), extra.as_object()) {
            for (k, v) in e {
                b.insert(k.clone(), v.clone());
            }
        }
        base
    }

    fn ok(data: Value) -> GhOutput {
        GhOutput {
            code: 0,
            stdout: json!({ "data": data }).to_string(),
            stderr: String::new(),
        }
    }

    fn cfg() -> Config {
        Config::parse(&json!({})).unwrap()
    }

    fn item(v: Value) -> PrItem {
        let polled = parse_response(
            &ok(json!({"viewer": {"login": "luke", "pullRequests": {"nodes": [v]}}})),
            &cfg(),
        )
        .unwrap();
        serde_json::from_value(polled[0].item.clone()).unwrap()
    }

    #[test]
    fn query_names_each_followed_pr_and_quotes_names() {
        let q = build_query(&["acme/app#12".into(), "bad".into()], false);
        assert!(q.starts_with("query { viewer { login } p0: repository(owner: \"acme\", name: \"app\") { pullRequest(number: 12) { ...PR } } }"));
        assert!(q.contains("fragment PR on PullRequest {"));
        assert!(!q.contains("p1:"));
        assert!(build_query(&[], true).contains("pullRequests(states: OPEN, first: 50"));
    }

    #[test]
    fn config_defaults_and_bad_refs() {
        assert_eq!(
            cfg(),
            Config {
                mine: true,
                prs: vec![],
                trusted_logins: vec![]
            }
        );
        assert!(Config::parse(&json!({"prs": ["acme/app"]})).is_err());
        assert!(Config::parse(&json!({"nope": 1})).is_err());
    }

    #[test]
    fn merged_prs_keep_being_followed_until_they_report() {
        let prev = vec![
            ("acme/app#1".into(), json!({"state": "OPEN"})),
            ("acme/app#2".into(), json!({"state": "MERGED"})),
        ];
        let c = Config::parse(&json!({"prs": ["acme/app#1", "x/y#3"]})).unwrap();
        assert_eq!(refs_to_follow(&c, &prev), vec!["acme/app#1", "x/y#3"]);
        let c = Config::parse(&json!({"mine": false})).unwrap();
        assert_eq!(refs_to_follow(&c, &prev), vec!["acme/app#1"]);
    }

    #[test]
    fn snapshot_has_the_ts_shape() {
        let p = item(pr(json!({"comments": {"nodes": [
            {"databaseId": 5, "url": "u", "body": "hi", "authorAssociation": "NONE", "author": {"login": "x"}}
        ]}})));
        let v = serde_json::to_value(&p).unwrap();
        let keys: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(
            keys,
            [
                "repo",
                "number",
                "url",
                "title",
                "author",
                "viewer",
                "state",
                "draft",
                "headRef",
                "headSha",
                "mergeable",
                "reviewDecision",
                "checks",
                "comments"
            ]
        );
        assert_eq!(
            v["comments"][0],
            json!({"id": "5", "kind": "comment", "author": "x", "association": "NONE", "trusted": false, "url": "u", "body": "hi"})
        );
    }

    #[test]
    fn odd_fields_fall_back_instead_of_dropping_the_pr() {
        let p = item(pr(
            json!({"isDraft": "yes", "author": null, "commits": 5, "mergeable": null}),
        ));
        assert_eq!(
            (p.draft, p.author.as_str(), p.checks, p.mergeable.as_str()),
            (false, "ghost", None, "UNKNOWN")
        );
        // No number: not a PR.
        let polled = parse_response(
            &ok(json!({"viewer": {"login": "luke", "pullRequests": {"nodes": [{"url": "x"}]}}})),
            &cfg(),
        )
        .unwrap();
        assert!(polled.is_empty());
    }

    #[test]
    fn errors_fail_the_poll_only_when_nothing_came_back() {
        let out = GhOutput {
            code: 0,
            stdout: json!({"data": {"viewer": {"login": "luke"}}, "errors": [{"message": "Could not resolve"}]}).to_string(),
            stderr: String::new(),
        };
        assert_eq!(
            parse_response(&out, &cfg()).unwrap_err(),
            "GraphQL: Could not resolve"
        );
        let out = GhOutput {
            code: 0,
            stdout: json!({"data": {"viewer": {"login": "luke"}, "p0": null, "p1": {"pullRequest": pr(json!({}))}}, "errors": [{"message": "p0"}]}).to_string(),
            stderr: String::new(),
        };
        assert_eq!(parse_response(&out, &cfg()).unwrap().len(), 1);
        let failed = GhOutput {
            code: 4,
            stdout: String::new(),
            stderr: "  gh: not logged in \n".into(),
        };
        assert_eq!(
            parse_response(&failed, &cfg()).unwrap_err(),
            "gh api graphql failed (4): gh: not logged in"
        );
    }

    #[test]
    fn named_pr_that_is_also_mine_appears_once() {
        let polled = parse_response(
            &ok(json!({"viewer": {"login": "luke", "pullRequests": {"nodes": [pr(json!({}))]}}, "p0": {"pullRequest": pr(json!({"title": "later"}))}})),
            &cfg(),
        )
        .unwrap();
        assert_eq!(polled.len(), 1);
        assert_eq!(polled[0].item["title"], "later");
    }

    fn kinds(c: &[Change]) -> Vec<(&str, &str)> {
        c.iter()
            .map(|c| (c.kind.as_str(), c.observation_key.as_str()))
            .collect()
    }

    #[test]
    fn diff_reports_each_fact_once_per_sha_or_comment() {
        let p = item(pr(json!({
            "commits": {"nodes": [{"commit": {"statusCheckRollup": {"state": "FAILURE"}}}]},
            "mergeable": "CONFLICTING",
            "reviewDecision": "CHANGES_REQUESTED",
            "reviews": {"nodes": [
                {"databaseId": 7, "url": "r", "body": "", "state": "CHANGES_REQUESTED", "authorAssociation": "MEMBER", "author": {"login": "bob"}},
                {"databaseId": 8, "url": "r8", "body": "see line 3", "state": "COMMENTED", "authorAssociation": "NONE", "author": {"login": "eve"}}
            ]},
            "comments": {"nodes": [{"databaseId": 9, "url": "c", "body": "lgtm", "authorAssociation": "NONE", "author": {"login": "luke"}}]},
        })));
        let c = diff(false, &p);
        assert_eq!(
            kinds(&c),
            [
                ("pr.opened", "opened"),
                ("pr.ci_failed", "ci_failed@abcdef1234"),
                ("pr.conflict", "conflict@abcdef1234"),
                ("pr.changes_requested", "changes_requested@7"),
                ("pr.commented", "comment@9"),
                ("pr.commented", "review@8"),
            ]
        );
        assert_eq!(c[1].summary, "PR acme/app#12: CI failed on abcdef1");
        assert_eq!(c[3].summary, "PR acme/app#12: changes requested by @bob");
        assert_eq!(c[3].data["author"], "bob");
        // The person's own comment is marked self; a stranger's review is untrusted.
        assert_eq!(
            (c[4].data["self"].clone(), c[4].data["trusted"].clone()),
            (json!(true), json!(true))
        );
        assert_eq!(
            (c[5].data["self"].clone(), c[5].data["trusted"].clone()),
            (json!(false), json!(false))
        );
        let keys: Vec<&str> = c[5].data.keys().map(String::as_str).collect();
        assert_eq!(
            keys,
            [
                "repo",
                "number",
                "url",
                "sha",
                "headRef",
                "trusted",
                "author",
                "association",
                "commentId",
                "commentUrl",
                "self"
            ]
        );
        assert_eq!(c[0].data["headRef"], "captain/t_1");
    }

    #[test]
    fn approval_merge_and_close() {
        let p = item(pr(
            json!({"state": "MERGED", "reviewDecision": "APPROVED", "reviews": {"nodes": [
                {"databaseId": 3, "url": "r", "body": "", "state": "APPROVED", "authorAssociation": "MEMBER", "author": {"login": "bob"}}
            ]}}),
        ));
        assert_eq!(
            kinds(&diff(true, &p)),
            [("pr.approved", "approved@3"), ("pr.merged", "merged")]
        );
        let p = item(pr(
            json!({"state": "CLOSED", "commits": {"nodes": [{"commit": {"statusCheckRollup": {"state": "SUCCESS"}}}]}}),
        ));
        assert_eq!(
            kinds(&diff(true, &p)),
            [
                ("pr.ci_passed", "ci_passed@abcdef1234"),
                ("pr.closed", "closed")
            ]
        );
    }
}
