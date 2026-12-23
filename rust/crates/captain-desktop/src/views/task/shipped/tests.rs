use serde_json::json;

use super::*;

fn note(text: &str) -> Item {
    Item {
        kind: "task.logged".into(),
        actor: "system".into(),
        text: format!("note: {text}"),
    }
}

const LANDED: &str = "No PR host: merged captain/t_01a2 into main by fast-forward, 2c51dea → 77f8b9b. \
    Previous main was 2c51dea1f48c; to undo: git -C /r/todo-app reset --keep 2c51dea1f48c";

#[test]
fn a_landing_without_a_pr_host_says_where_it_went() {
    let s = read(&[
        note("Pushed captain/t_01a2 to origin, a local repository: no PR to open."),
        note(LANDED),
    ]);
    let (text, tone, branch) = s.outcome.clone().expect("outcome");
    assert!(
        text.contains("main") && text.contains("2c51dea → 77f8b9b"),
        "{text}"
    );
    assert_eq!(tone, Tone::Success);
    // A landing after other work says so at its end.
    let after = format!(
        "{LANDED}. Other work had landed on main first: merged it into the branch, and the verify commands passed again (make)"
    );
    assert_eq!(read(&[note(&after)]).outcome, s.outcome);
    assert_eq!(branch.as_deref(), Some("captain/t_01a2"));
    assert!(s.prs.is_empty());
    let g = merge(Vec::new(), &s);
    assert_eq!(g.len(), 1);
    assert_eq!(g[0].links[0].id, "shipped");
    assert_eq!(g[0].links[0].open, Open::None);
    assert_eq!(g[0].links[0].tone, Some(Tone::Success));
}

#[test]
fn work_merged_by_hand_no_longer_needs_the_person() {
    let s = read(&[
        note(
            "There is no PR host, so Captain merges finished work into main itself, but /r has uncommitted changes.",
        ),
        note("Merged by hand: captain/t_1 is on main now."),
    ]);
    let (text, tone, branch) = s.outcome.expect("outcome");
    assert!(text.contains("main"), "{text}");
    assert_eq!(tone, Tone::Success);
    assert_eq!(branch.as_deref(), Some("captain/t_1"));
}

#[test]
fn prs_from_notes_join_the_pr_group_once() {
    let s = read(&[
        note("PR attached (opened by Captain, draft): https://github.com/o/r/pull/7"),
        note("PR attached (its branch captain/t_1): https://github.com/o/r/pull/7"),
        note("Pushed b; it already has a PR: https://github.com/o/r/pull/9"),
        // Not a ship note: an agent's own text mentioning a PR does not count.
        Item {
            kind: "task.logged".into(),
            actor: "worker".into(),
            text: "note: see https://github.com/o/r/pull/8".into(),
        },
    ]);
    assert_eq!(
        s.prs,
        [
            NotedPr {
                url: "https://github.com/o/r/pull/7".into(),
                draft: true
            },
            NotedPr {
                url: "https://github.com/o/r/pull/9".into(),
                draft: false
            },
        ]
    );
    // #9 is already an artifact: only #7 is added, and no 交付 row next to a PR.
    let known = Group {
        title: "PR",
        links: vec![Link {
            id: "af_1".into(),
            label: "PR 9".into(),
            open: Open::Url("https://github.com/o/r/pull/9".into()),
            note: None,
            pr: Some("https://github.com/o/r/pull/9".into()),
            tone: None,
        }],
    };
    let g = merge(vec![known], &s);
    assert_eq!(g.len(), 1);
    let urls: Vec<_> = g[0].links.iter().filter_map(|l| l.pr.as_deref()).collect();
    assert_eq!(
        urls,
        [
            "https://github.com/o/r/pull/9",
            "https://github.com/o/r/pull/7"
        ]
    );
}

#[test]
fn a_pr_the_daemon_recorded_is_left_to_the_strip() {
    let artifact = Artifact {
        id: "af_1".into(),
        kind: "pr".into(),
        target: "https://github.com/o/r/pull/9".into(),
        ..Artifact::default()
    };
    let shipped = read(&[
        note("PR attached (opened by Captain): https://github.com/o/r/pull/9"),
        note("PR attached (opened by Captain): https://github.com/o/r/pull/7"),
    ]);
    let left = without_known_prs(merge(Vec::new(), &shipped), &[artifact]);
    let urls: Vec<_> = left.iter().flat_map(|g| &g.links).collect();
    assert_eq!(urls.len(), 1);
    assert_eq!(urls[0].pr.as_deref(), Some("https://github.com/o/r/pull/7"));
}

#[test]
fn failures_need_the_person() {
    for n in [
        "Could not push captain/t_1 to origin: denied",
        "Pushed captain/t_1, but gh could not open a PR: no auth",
        "There is no PR host, so Captain merges finished work into main itself, but main kept getting new commits while Captain was merging.",
        "There is no PR host, so Captain merges a finished tree into main itself, but /r has uncommitted changes.",
    ] {
        let (_, tone, _) = read(&[note(n)]).outcome.expect(n);
        assert_eq!(tone, Tone::NeedsYou, "{n}");
    }
    let (_, tone, _) = read(&[note(
        "Nothing to open a PR for: captain/t_1 has no commits beyond main.",
    )])
    .outcome
    .expect("nothing");
    assert_eq!(tone, Tone::Muted);
    let off = "Not delivered, git.pullRequest is off: captain/t_1 is not in main. To deliver it: x";
    let (_, tone, branch) = read(&[note(off)]).outcome.expect("off");
    assert_eq!(
        (tone, branch.as_deref()),
        (Tone::Muted, Some("captain/t_1"))
    );
    assert_eq!(read(&[note("plan check started")]), Shipped::default());
}

#[test]
fn history_pages_and_calls() {
    let c = history_call("t_1", Some("42"));
    assert_eq!(c.method, "task.history");
    assert_eq!(c.params, json!({"id": "t_1", "limit": 500, "cursor": "42"}));
    let (items, next) = read_page(&json!({
        "items": [{"seq": 1, "ts": "x", "actor": "system", "type": "task.logged", "text": "note: hi"}],
        "nextCursor": "1"
    }));
    assert_eq!(items.len(), 1);
    assert_eq!(next.as_deref(), Some("1"));
    assert_eq!(read_page(&json!("garbage")), (Vec::new(), None));
}

fn event(kind: &str, text: &str) -> Item {
    Item {
        kind: kind.into(),
        actor: "user".into(),
        text: text.into(),
    }
}

#[test]
fn a_reopened_task_says_its_landing_and_verdict_were_the_last_round() {
    // Y25: the green 已直接合入 main and 通过 stayed after 重新打开.
    let verdict = event("task.verdict_recorded", "pass 1/1");
    let reopen = event(
        "task.updated",
        "intent: done → todo; phase: approved → approved",
    );
    let landed = [note(LANDED), verdict.clone()];
    assert!(!read(&landed).outcome_old);
    assert!(!verdict_is_old(&landed));
    let h = [note(LANDED), verdict.clone(), reopen.clone()];
    assert!(read(&h).outcome_old);
    assert!(verdict_is_old(&h));
    let g = merge(Vec::new(), &read(&h));
    let link = &g[0].links[0];
    assert!(
        link.label.starts_with("上一轮：") && link.label.contains("重新打开"),
        "{}",
        link.label
    );
    assert_eq!(link.tone, Some(Tone::Muted));
    // Checked and landed again: the newest round's, not the first.
    let again = [note(LANDED), verdict.clone(), reopen, verdict, note(LANDED)];
    assert!(!read(&again).outcome_old);
    assert!(!verdict_is_old(&again));
    // Marking it done again or moving it is no reopening.
    assert!(!reopened(&event("task.updated", "intent: todo → done")));
    assert!(!reopened(&event(
        "task.updated",
        "intent: done → cancelled"
    )));
    assert!(reopened(&event(
        "task.updated",
        "title: a → b; intent: cancelled → todo"
    )));
}
