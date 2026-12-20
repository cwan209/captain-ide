use captain_protocol::ErrorCode;
use serde_json::{Value, json};

use super::model::{
    Body, DiffResult, DiffView, FileStatus, ReadResult, Row, diff_call, parse, rows,
};

const T1: &str = "t_00000000000000000000000000000001";
const T2: &str = "t_00000000000000000000000000000002";

fn diff() -> Value {
    json!({
        "taskId": T1, "view": "tree", "base": "abc", "head": "def", "patch": null,
        "truncated": false, "note": null,
        "files": [
            {"path": "src/a.rs", "oldPath": null, "status": "modified", "additions": 3,
             "deletions": 1, "binary": false, "tasks": [T1]},
            {"path": "src/new.rs", "oldPath": "src/old.rs", "status": "renamed", "additions": 0,
             "deletions": 0, "binary": false, "tasks": [T1]},
            {"path": "logo.png", "oldPath": null, "status": "added", "additions": null,
             "deletions": null, "binary": true, "tasks": [T1]},
        ],
        "pending": [{"taskId": T2, "title": "写测试", "view": "worktree", "files": [
            {"path": "tests/a.rs", "oldPath": null, "status": "added", "additions": 9,
             "deletions": 0, "binary": false, "tasks": [T2]}]}],
        "overlaps": [{"path": "src/a.rs", "taskIds": [T1, T2]}],
    })
}

#[test]
fn files_then_unmerged_subtasks_with_renames_binaries_and_overlaps() {
    let d = parse("code.diff", diff()).unwrap_or_default();
    let r = rows(&d);
    assert_eq!(r.len(), 4);
    let Row::File {
        label,
        counts,
        overlap,
        status,
        ..
    } = &r[0]
    else {
        unreachable!("file row")
    };
    assert_eq!(
        (label.as_str(), counts.as_str(), *overlap),
        ("src/a.rs", "+3 −1", true)
    );
    assert_eq!(status.letter(), 'M');
    let Row::File { label, overlap, .. } = &r[1] else {
        unreachable!("rename")
    };
    assert_eq!(
        (label.as_str(), *overlap),
        ("src/old.rs → src/new.rs", false)
    );
    let Row::File { counts, .. } = &r[2] else {
        unreachable!("binary")
    };
    assert_eq!(counts, "二进制");
    assert_eq!(
        r[3],
        Row::Pending {
            task_id: T2.into(),
            title: "写测试".into(),
            files: 1
        }
    );
}

#[test]
fn a_status_or_view_from_a_newer_daemon_still_parses() {
    let mut v = diff();
    v["view"] = json!("future");
    v["files"][0]["status"] = json!("conflicted");
    let d: DiffResult = parse("code.diff", v).unwrap_or_default();
    assert_eq!(d.view, DiffView::Other);
    assert_eq!(d.files[0].status, FileStatus::Other);
}

#[test]
fn a_reply_that_does_not_fit_is_a_validation_error_naming_the_method() {
    let e = parse::<DiffResult>("code.diff", json!({"files": 3}));
    let Err(e) = e else { unreachable!("must fail") };
    assert_eq!(e.code(), ErrorCode::Validation);
    assert!(e.body.message.contains("code.diff"));
}

#[test]
fn one_file_patch_call() {
    let c = diff_call(T1, Some("src/a.rs"));
    assert_eq!(c.method, "code.diff");
    assert_eq!(c.params, json!({"taskId": T1, "path": "src/a.rs"}));
    assert_eq!(diff_call(T1, None).params, json!({"taskId": T1}));
}

#[test]
fn read_body_says_why_it_shows_no_text() {
    let r = |binary, too_large, size, content: Option<&str>| ReadResult {
        path: "x".into(),
        size,
        binary,
        too_large,
        content: content.map(str::to_owned),
    };
    assert_eq!(
        r(false, false, 2, Some("hi")).body(),
        Body::Text("hi".into())
    );
    assert_eq!(
        r(true, false, 2, None).body(),
        Body::Note("二进制文件，不显示内容".into())
    );
    assert_eq!(
        r(false, true, 3 << 20, None).body(),
        Body::Note("文件太大（3.0 MB），不显示内容".into())
    );
}
