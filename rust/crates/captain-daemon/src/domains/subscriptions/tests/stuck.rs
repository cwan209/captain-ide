//! Checks that could not run are one card for all the PRs of tasks, and nothing for an agent.

use super::*;

fn key(n: u32) -> String {
    format!("acme/app#{n}")
}

fn snap(head: &str, sha: &str) -> Value {
    json!({"state": "OPEN", "draft": false, "title": "Resize", "checks": "ERROR",
        "reviewDecision": null, "mergeable": "MERGEABLE", "headRef": head, "headSha": sha,
        "comments": []})
}

fn stuck(n: u32, head: &str) -> Value {
    json!({"kind": "pr.ci_stuck", "observationKey": "ci_stuck@abc",
        "summary": format!("PR {}: its checks could not run", key(n)),
        "data": {"repo": "acme/app", "number": n, "url": format!("https://github.com/acme/app/pull/{n}"),
            "sha": "abc", "headRef": head, "trusted": true, "failing": ["mac"],
            "stuck": "only 27 GB free"}})
}

/// Each PR's number, its branch and whether this look finds it stuck; the others have a new commit.
async fn look(h: &H, prs: &[(u32, &str, bool)], news: &[u32]) {
    h.rt.clock.advance(1000);
    let keys: Vec<String> = prs.iter().map(|(n, ..)| key(*n)).collect();
    let items: Vec<(&str, Value)> = (prs.iter().zip(&keys))
        .map(|((_, head, is), k)| (k.as_str(), snap(head, if *is { "abc" } else { "def" })))
        .collect();
    let changes: Vec<(&str, Value)> = (prs.iter().zip(&keys))
        .filter(|((n, ..), _)| news.contains(n))
        .map(|((n, head, _), k)| (k.as_str(), stuck(*n, head)))
        .collect();
    h.observe(&items, &changes);
    wait().await;
    h.watch.subscriptions.service.retire_finished().unwrap();
}

#[tokio::test(start_paused = true)]
async fn one_card_for_all_until_none_waits() {
    let h = H::new().await;
    h.watch_as(
        "system",
        json!({"source": "gh", "match": {"kind": {"eq": "pr.ci_failed"}}, "actions": [{"do": "ask_user"}]}),
    );
    let heads: Vec<String> = (0..3)
        .map(|n| {
            let t = create(&h.store, json!({"title": format!("T{n}")}));
            live_run(&h.store, Some(&t.id), RunRole::Worker);
            format!("captain/{}", t.id)
        })
        .collect();
    let (a, b, c) = (heads[0].as_str(), heads[1].as_str(), heads[2].as_str());
    look(&h, &[(4, "claude/other", true)], &[4]).await;
    assert!(h.open_asks().is_empty(), "not of a task");

    look(&h, &[(1, a, true), (2, b, true)], &[1, 2]).await;
    let asks = h.open_asks();
    let [ask] = asks.as_slice() else {
        panic!("{asks:?}")
    };
    assert!(
        ask.body
            .starts_with("Checks could not run on 2 pull requests.")
    );
    assert!(ask.body.contains("\nFailed checks: `mac`\n"));
    assert!(ask.body.contains("\nonly 27 GB free\n"));
    assert!(
        ask.body
            .ends_with("/pull/1\nhttps://github.com/acme/app/pull/2")
    );
    assert!(h.sends().is_empty(), "nothing for an agent to do");

    // A third one joins them, and is the last to go.
    look(&h, &[(1, a, true), (2, b, true), (3, c, true)], &[3]).await;
    look(&h, &[(1, a, false), (2, b, false), (3, c, true)], &[]).await;
    assert_eq!(h.open_asks().len(), 1);
    look(&h, &[(1, a, false), (2, b, false), (3, c, false)], &[]).await;
    assert!(h.open_asks().is_empty());
}
