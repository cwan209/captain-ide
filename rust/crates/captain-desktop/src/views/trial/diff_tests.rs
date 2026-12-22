use serde_json::{Value, json};

use super::diff::{Mode, Of, Pane, pane_text};
use super::req::Req;
use super::state::TrialState;
use super::state_tests::{ok, opened, show};

fn read(of: Of, path: Option<&str>) -> Req {
    Req::Diff {
        trial: "tr_2".into(),
        task: "t_1".into(),
        of,
        path: path.map(str::to_owned),
    }
}

fn files(paths: &[&str]) -> Value {
    let list: Vec<_> = paths
        .iter()
        .map(|p| {
            json!({"path": p, "status": "modified", "additions": 3, "deletions": 1,
            "binary": std::path::Path::new(p).extension().is_some_and(|x| x == "png")})
        })
        .collect();
    json!({"files": list})
}

/// The same trial on a task with its own work.
fn with_original() -> TrialState {
    let mut s = opened();
    let mut v = show("done");
    v["baseline"] = json!({"branch": "captain/t_1", "sha": "0123", "diff": {"files": 1}});
    let shown = Req::Show {
        trial: "tr_2".into(),
    };
    s.reply(&shown, ok(v));
    s
}

#[test]
fn two_variants_side_by_side_one_file_at_a_time() {
    let mut s = opened();
    let (one, two) = (Of::Variant(1), Of::Variant(2));
    assert_eq!(s.compare(1), [read(one, None)]);
    assert_eq!(s.compare(2), [read(two, None)]);
    assert_eq!(s.compare.columns(), [one, two]);
    // Which file is first depends on both lists: no patch is read before the second is in.
    assert!(s.reply(&read(one, None), ok(files(&["b.rs"]))).is_empty());
    assert_eq!(s.compare.pane(two), Pane::Loading);
    let next = s.reply(&read(two, None), ok(files(&["a.rs", "b.rs", "c.png"])));
    assert_eq!(s.compare.paths(), ["a.rs", "b.rs", "c.png"]);
    // It opens on the file both changed.
    assert_eq!(next, [read(one, Some("b.rs")), read(two, Some("b.rs"))]);
    assert_eq!(s.compare.counts(two).as_deref(), Some("+3 −1"));
    s.reply(
        &read(two, Some("b.rs")),
        ok(json!({"patch": "@@ -1 +1 @@\n-x\n+y\n", "truncated": true})),
    );
    let Pane::Patch { text, truncated } = s.compare.pane(two) else {
        panic!("{:?}", s.compare.pane(two));
    };
    assert!(text.contains("+y") && truncated);
    // Another file is read when it is opened; a second look reads nothing again.
    assert_eq!(s.compare_file("a.rs"), [read(two, Some("a.rs"))]);
    assert_eq!(s.compare.pane(one), Pane::Untouched);
    assert!(s.compare_file("b.rs").is_empty());
    // A binary file has nothing to read.
    assert!(s.compare_file("c.png").is_empty());
    assert_eq!(s.compare.pane(two), Pane::Binary);
}

#[test]
fn only_the_differences_compares_the_two_directly() {
    let mut s = opened();
    s.compare(2);
    // One alone has nothing to differ from.
    assert!(s.compare_mode(Mode::Between).is_empty());
    assert_eq!(s.compare.mode(), Mode::Each);
    let both = Of::Between(1, 2);
    assert_eq!(s.compare(1), [read(both, None)]);
    assert_eq!(
        read(both, None).params(),
        json!({"trialId": "tr_2", "a": 1, "b": 2})
    );
    s.reply(&read(both, None), ok(files(&[])));
    let same = pane_text(both, s.compare.pane(both));
    assert_eq!(same.as_deref(), Some("这两份一模一样"));
}

#[test]
fn ticks_come_and_go_and_a_third_replaces_the_older() {
    let mut s = opened();
    s.compare(1);
    s.compare(2);
    s.compare(3);
    assert_eq!(s.compare.ticks(), [2, 3]);
    s.compare(2);
    assert_eq!(s.compare.ticks(), [3]);
    assert!(s.compare(3).is_empty() && s.compare.ticks().is_empty());
}

#[test]
fn a_variant_is_first_set_beside_the_tasks_own_work() {
    let mut s = with_original();
    assert_eq!(
        s.compare(2),
        [read(Of::Own, None), read(Of::Variant(2), None)]
    );
    assert_eq!(s.compare.ticks(), [0, 2]);
    // The task's own changes are its 代码 tab's.
    let own = read(Of::Own, Some("a.rs"));
    assert_eq!(own.method(), "code.diff");
    assert_eq!(own.params(), json!({"taskId": "t_1", "path": "a.rs"}));
    assert_eq!(
        read(Of::Between(0, 2), None).params(),
        json!({"trialId": "tr_2", "a": 2, "original": true})
    );
    // Without #0 the variant stands alone, and ticking it off closes the comparison.
    s.compare(0);
    assert_eq!(s.compare.columns(), [Of::Variant(2)]);
    s.compare(2);
    assert!(s.compare.columns().is_empty());
}

#[test]
fn what_could_not_be_read_says_so_and_is_tried_again() {
    use captain_protocol::{CaptainError, ErrorCode};
    let mut s = opened();
    s.compare(1);
    let gone = || Err(CaptainError::new(ErrorCode::NotFound, "gone"));
    s.reply(&read(Of::Variant(1), None), gone());
    assert!(matches!(s.compare.pane(Of::Variant(1)), Pane::Failed(_)));
    assert!(s.compare(1).is_empty());
    assert_eq!(s.compare(1), [read(Of::Variant(1), None)]);
}

#[test]
fn another_trials_changes_are_never_shown_as_this_ones() {
    let mut s = opened();
    s.compare(1);
    s.step(false);
    assert!(s.compare.ticks().is_empty());
    let late = s.reply(&read(Of::Variant(1), None), ok(files(&["a.rs"])));
    assert!(late.is_empty() && s.compare.side(Of::Variant(1)).is_none());
}
