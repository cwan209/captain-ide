use serde_json::json;

use super::diff::DiffView;
use super::launch::Spec;
use super::req::Req;

#[test]
fn methods_params_and_options() {
    let spec = Spec::Preset("quick".into());
    let est = Req::Estimate {
        task: "t_1".into(),
        spec: spec.clone(),
    };
    let start = Req::Start {
        task: "t_1".into(),
        spec,
    };
    assert_eq!(
        (est.method(), est.dry_run(), est.confirmed()),
        ("trial.start", true, false)
    );
    assert_eq!(
        (start.method(), start.dry_run(), start.confirmed()),
        ("trial.start", false, true)
    );
    assert_eq!(est.params(), start.params());
    let diff = Req::Diff {
        trial: "tr_1".into(),
        a: 2,
        b: None,
        path: Some("a.rs".into()),
    };
    assert_eq!(
        diff.params(),
        json!({"trialId": "tr_1", "a": 2, "path": "a.rs"})
    );
    let original = Req::Diff {
        trial: "tr_1".into(),
        a: 2,
        b: Some(0),
        path: None,
    };
    assert_eq!(
        original.params(),
        json!({"trialId": "tr_1", "a": 2, "original": true})
    );
    let pick = Req::Pick {
        trial: "tr_1".into(),
        variant: 1,
        reason: "便宜".into(),
    };
    assert_eq!(
        pick.params(),
        json!({"trialId": "tr_1", "variant": 1, "reason": "便宜"})
    );
    assert!(pick.confirmed());
    assert_eq!(
        Req::List { task: "t_1".into() }.params(),
        json!({"taskId": "t_1"})
    );
    assert_eq!(Req::Stats.method(), "trial.stats");
}

#[test]
fn a_diff_reads_text_files_only_and_counts_down() {
    let mut d = DiffView {
        title: DiffView::title(1, None),
        a: 1,
        ..DiffView::default()
    };
    assert_eq!(d.title, "#1 对比基线");
    let want = d.listed(&json!({"files": [
        {"path": "a.rs", "status": "modified"},
        {"path": "b.png", "status": "added", "binary": true},
        {"path": "c.rs", "status": "deleted"}]}));
    assert_eq!(want, ["a.rs", "c.rs"]);
    assert!(!d.ready());
    d.part("a.rs", Ok(&json!({"patch": "+x", "truncated": true})));
    d.part("c.rs", Err("gone".into()));
    assert!(d.ready() && d.truncated);
    assert_eq!(d.files[0].patch.as_deref(), Some("+x"));
    assert_eq!(d.files[2].error.as_deref(), Some("gone"));
}

#[test]
fn a_whole_patch_for_one_file_needs_no_more_reads() {
    let mut d = DiffView::default();
    let want = d.listed(&json!({"files": [{"path": "a.rs"}], "patch": "+y"}));
    assert!(want.is_empty() && d.ready());
    assert_eq!(d.files[0].patch.as_deref(), Some("+y"));
}
