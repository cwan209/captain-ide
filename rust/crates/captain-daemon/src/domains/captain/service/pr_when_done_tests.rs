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
