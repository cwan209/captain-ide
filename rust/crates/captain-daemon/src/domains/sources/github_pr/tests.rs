#![allow(clippy::needless_pass_by_value)]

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
