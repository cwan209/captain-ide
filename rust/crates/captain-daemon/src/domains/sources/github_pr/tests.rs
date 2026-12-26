#![allow(clippy::needless_pass_by_value)]

use super::*;
use crate::clock::ms_from_iso;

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
        &[],
    )
    .unwrap()
    .items;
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
            "baseRef",
            "headSha",
            "mergeCommit",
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
        &[],
    )
    .unwrap()
    .items;
    assert!(polled.is_empty());
}

const GONE: &str = "Could not resolve to a Repository with the name 'acme/old'.";

/// What gh answers when part of the query failed: the rest of the data, the errors, exit code 1.
fn partial(data: Value, errors: Value) -> GhOutput {
    GhOutput {
        code: 1,
        stdout: json!({ "data": data, "errors": errors }).to_string(),
        stderr: format!("gh: {GONE}\n"),
    }
}

#[test]
fn one_refused_pr_does_not_hide_the_others() {
    let refs = ["acme/old#3", "sso/app#4", "acme/app#12", "acme/app#99"].map(str::to_owned);
    let out = partial(
        json!({
            "viewer": {"login": "luke"},
            "p0": null,
            "p1": null,
            "p2": {"pullRequest": pr(json!({}))},
            "p3": {"pullRequest": null},
        }),
        json!([
            {"type": "NOT_FOUND", "path": ["p0"], "message": GONE},
            {"type": "FORBIDDEN", "path": ["p1"], "message": "Resource protected by organization SAML enforcement."},
            {"type": "NOT_FOUND", "path": ["p3", "pullRequest"], "message": "Could not resolve to a PullRequest"},
        ]),
    );
    let got = parse_response(&out, &cfg(), &refs).unwrap();
    let keys: Vec<&str> = got.items.iter().map(|p| p.key.as_str()).collect();
    assert_eq!(keys, ["acme/app#12"]);
    // Gone is an answer; a refusal is not, so what was known about that PR has to stay.
    assert_eq!(got.refused, ["sso/app#4"]);
    assert_eq!(got.errors.len(), 3);
    // The person's own list may be empty and still be an answer.
    let mine = json!({"viewer": {"login": "luke", "pullRequests": {"nodes": []}}, "p0": null});
    let out = partial(
        mine,
        json!([{"type": "NOT_FOUND", "path": ["p0"], "message": GONE}]),
    );
    let got = parse_response(&out, &cfg(), &refs[..1]).unwrap();
    assert!(got.items.is_empty() && got.refused.is_empty());
}

#[test]
fn the_poll_fails_when_nothing_came_back() {
    let refs = ["acme/old#3".to_owned()];
    let none = json!({"viewer": {"login": "luke"}, "p0": null});
    let out = partial(none, json!([{"message": GONE}]));
    assert_eq!(
        parse_response(&out, &cfg(), &refs).unwrap_err(),
        format!("GraphQL: {GONE}")
    );
    for stdout in [
        "",
        "<html>502</html>",
        r#"{"errors":[{"type":"RATE_LIMITED"}]}"#,
    ] {
        let failed = GhOutput {
            code: 4,
            stdout: stdout.into(),
            stderr: "  gh: not logged in \n".into(),
        };
        assert_eq!(
            parse_response(&failed, &cfg(), &refs).unwrap_err(),
            "gh api graphql failed (4): gh: not logged in"
        );
    }
}

#[test]
fn named_pr_that_is_also_mine_appears_once() {
    let polled = parse_response(
        &ok(json!({"viewer": {"login": "luke", "pullRequests": {"nodes": [pr(json!({}))]}}, "p0": {"pullRequest": pr(json!({"title": "later"}))}})),
        &cfg(),
&[],    )
    .unwrap().items;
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
    let c = diff(&Before::default(), &p);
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
        kinds(&diff(&followed(), &p)),
        [("pr.approved", "approved@3"), ("pr.merged", "merged")]
    );
    let p = item(pr(
        json!({"state": "CLOSED", "commits": {"nodes": [{"commit": {"statusCheckRollup": {"state": "SUCCESS"}}}]}}),
    ));
    assert_eq!(
        kinds(&diff(&followed(), &p)),
        [
            ("pr.ci_passed", "ci_passed@abcdef1234"),
            ("pr.closed", "closed")
        ]
    );
}

/// GitHub gives no decision where no review is required, and an approval with words read as a comment
/// that waits for somebody (real Claude, 12/25).
#[test]
fn an_approval_is_one_without_a_required_review_and_with_words() {
    let review = |id: u64, state: &str, body: &str| {
        json!({"databaseId": id, "url": "r", "body": body, "state": state,
               "authorAssociation": "MEMBER", "author": {"login": "bob"}})
    };
    let news = |reviews: Value| {
        diff(
            &followed(),
            &item(pr(json!({"reviews": {"nodes": reviews}}))),
        )
    };
    let asked = review(1, "CHANGES_REQUESTED", "");
    let approved = news(json!([asked, review(2, "APPROVED", "Thanks.")]));
    assert_eq!(kinds(&approved), [("pr.commented", "review@2")]);
    assert_eq!(
        approved[0].summary,
        "PR acme/app#12: approved by @bob with a comment"
    );
    assert_eq!(approved[0].data["approves"], true);
    let silent = news(json!([asked, review(2, "APPROVED", "")]));
    assert_eq!(kinds(&silent), [("pr.approved", "approved@2")]);
    assert_eq!(kinds(&news(json!([review(2, "APPROVED", ""), asked]))), []);
}

#[test]
fn a_review_that_is_only_comments_on_the_code_is_news() {
    let review = |id: u64, by: &str, state: &str, inline: Value| {
        json!({"databaseId": id, "url": "r", "body": "", "state": state, "authorAssociation": "MEMBER",
               "author": {"login": by}, "comments": {"nodes": inline}})
    };
    let line = json!([{"path": "a.ts", "line": 3, "body": "leaks", "replyTo": null}]);
    let reply = json!([{"path": "a.ts", "line": null, "body": "ok", "replyTo": {"id": "x"}}]);
    let p = item(pr(json!({"reviews": {"nodes": [
        review(1, "bob", "COMMENTED", line.clone()),
        review(2, "bob", "COMMENTED", json!([])),
        review(3, "bob", "COMMENTED", reply.clone()),
        review(4, "bob", "APPROVED", line.clone()),
        // The gh login: the person's own review counts, an agent's answer in a thread does not.
        review(5, "luke", "COMMENTED", line.clone()),
        review(6, "luke", "COMMENTED", reply),
        review(7, "luke", "PENDING", line),
    ]}})));
    let news = diff(&followed(), &p);
    let keys: Vec<&str> = news.iter().map(|c| c.observation_key.as_str()).collect();
    assert_eq!(keys, ["review@1", "review@3", "review@4", "review@5"]);
    let v = serde_json::to_value(&p.comments[0]).unwrap();
    assert_eq!(
        v["inline"],
        json!([{"path": "a.ts", "line": 3, "body": "leaks", "reply": false}])
    );
}

fn followed() -> Before {
    Before {
        seen: true,
        ..Before::default()
    }
}

#[test]
fn what_was_written_before_a_pr_was_followed_is_history() {
    let mut p = item(pr(json!({
        "commits": {"nodes": [{"commit": {"statusCheckRollup": {"state": "FAILURE"}}}]},
        "comments": {"nodes": [{"databaseId": 9, "url": "c", "body": "why?", "createdAt": "2026-01-01T00:00:00Z",
            "authorAssociation": "NONE", "author": {"login": "bob"}}]},
        "reviews": {"nodes": [{"databaseId": 8, "url": "r", "body": "see line 3", "state": "COMMENTED",
            "submittedAt": "2026-01-01T09:00:00Z", "authorAssociation": "NONE", "author": {"login": "eve"}}]},
    })));
    let at: Vec<_> = p.comments.iter().map(|c| c.at.clone()).collect();
    assert_eq!(
        at,
        [
            Some("2026-01-01T00:00:00Z".into()),
            Some("2026-01-01T09:00:00Z".into())
        ]
    );
    let mut set = |at: &str| {
        for c in &mut p.comments {
            c.at = Some(at.into());
        }
        p.clone()
    };
    let last_poll = ms_from_iso("2026-01-02T00:00:00Z");
    let written = |before: &Before, p: &PrItem| -> Vec<bool> {
        diff(before, p)
            .iter()
            .filter(|c| c.kind == "pr.commented")
            .map(|c| c.old)
            .collect()
    };
    let new = Before::new(None, last_poll);
    let old = set("2026-01-01T00:00:00Z");
    assert!(written(&new, &old).iter().all(|o| *o));
    assert!(
        diff(&new, &old)
            .iter()
            .any(|c| c.kind == "pr.ci_failed" && !c.old)
    );
    let late = set("2026-01-02T00:00:01Z");
    assert!(written(&new, &late).iter().all(|o| !o));
    // A followed PR: written during an outage, so before the last poll, and still news.
    let seen = Before { seen: true, ..new };
    assert!(written(&seen, &old).iter().all(|o| !o));
    // Unless the last snapshot had it.
    let snapshot = serde_json::to_value(&old).unwrap();
    let shown = Before::new(Some(&snapshot), last_poll);
    assert!(written(&shown, &old).iter().all(|o| *o));
}

#[test]
fn a_pr_of_a_renamed_repository_is_found_under_its_new_name() {
    let refs = ["acme/was#12", "acme/app#12"].map(str::to_owned);
    let one = json!({"pullRequest": pr(json!({}))});
    let out = ok(json!({"viewer": {"login": "luke"}, "p0": one, "p1": one}));
    let got = parse_response(&out, &cfg(), &refs).unwrap();
    assert_eq!(got.items.len(), 1);
    assert_eq!(got.moved.len(), 1);
    assert_eq!(
        (got.moved[0].from.as_str(), got.moved[0].to.as_str()),
        ("acme/was#12", "acme/app#12")
    );
    assert_eq!(got.missing, []);
}
