use super::*;

#[test]
fn github_must_have_nothing_against_it() {
    let why = |ci: bool, json: &str| {
        let now: Now = serde_json::from_str(json).unwrap();
        not_yet(&now, ci)
    };
    let with = |checks: &str| {
        format!(
            r#"{{"headRefOid":"a","mergeable":"MERGEABLE","reviewDecision":"","statusCheckRollup":{checks}}}"#
        )
    };
    let ok = r#"[{"conclusion":"SUCCESS"},{"conclusion":"SKIPPED"},{"state":"SUCCESS"}]"#;
    assert_eq!(why(true, &with(ok)), None);
    assert_eq!(why(false, &with("[]")), None);
    for (ci, checks) in [
        (true, "[]"),
        (false, r#"[{"conclusion":"","status":"IN_PROGRESS"}]"#),
        (true, r#"[{"conclusion":"SUCCESS"},{"state":"PENDING"}]"#),
        (true, r#"[{"conclusion":"FAILURE"}]"#),
        (true, r#"[{"conclusion":"CANCELLED"}]"#),
    ] {
        assert!(why(ci, &with(checks)).is_some(), "{checks}");
    }
    let bad = with(ok).replace("MERGEABLE", "CONFLICTING");
    assert!(why(true, &bad).is_some());
    let bad = with(ok).replace(
        r#""reviewDecision":"""#,
        r#""reviewDecision":"CHANGES_REQUESTED""#,
    );
    assert!(why(true, &bad).is_some());
}

#[test]
fn a_wish_added_after_the_first_pr_has_no_promise() {
    let pr = |url: &str, task: &str, at: &str| Artifact {
        id: url.into(),
        kind: "pr".into(),
        ref_: url.into(),
        title: None,
        state: "open".into(),
        task_id: task.into(),
        created_by: "system".into(),
        created_at: at.into(),
    };
    let first = pr("u1", "top", "2026-12-26T10:00");
    let alone = [first.clone()];
    assert!(!is_later_wish(&alone, "u1", "2026-12-26T09:00"));
    let later = [first.clone(), pr("u2", "sub", "2026-12-26T11:00")];
    assert!(is_later_wish(&later, "u2", "2026-12-26T10:30"));
    assert!(!is_later_wish(&later, "u1", "2026-12-26T09:00"));
    // Subtasks of the plan, each with a PR of its own, were all there before the first PR.
    assert!(!is_later_wish(&later, "u2", "2026-12-26T09:10"));
    // The task was opened again after its PR, and has a second one.
    let again = [first, pr("u2", "top", "2026-12-26T11:00")];
    assert!(is_later_wish(&again, "u2", "2026-12-26T09:00"));
    // A PR the person linked says nothing about when work began.
    let mut linked = later;
    linked[0].created_by = "user".into();
    assert!(!is_later_wish(&linked, "u2", "2026-12-26T10:30"));
}
