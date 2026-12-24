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
    let Row::File {
        label,
        overlap,
        old,
        ..
    } = &r[1]
    else {
        unreachable!("rename")
    };
    assert_eq!(
        (label.as_str(), *overlap),
        ("src/old.rs → src/new.rs", false)
    );
    assert_eq!(old.as_deref(), Some("src/old.rs"));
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

mod patches {
    use super::super::model::{ChangedFile, DiffResult};
    use super::super::patches::{PREFETCH_MAX, Patch, Patches, Sig, sig_in};

    fn file(path: &str, adds: u64) -> ChangedFile {
        ChangedFile {
            path: path.into(),
            additions: Some(adds),
            deletions: Some(0),
            ..ChangedFile::default()
        }
    }

    fn patch(text: &str) -> Patch {
        Patch {
            text: text.into(),
            cut: false,
        }
    }

    #[test]
    fn a_patch_cut_by_the_daemon_loses_its_half_line_and_says_so() {
        let reply = |patch: Option<&str>, truncated| DiffResult {
            patch: patch.map(str::to_owned),
            truncated,
            ..DiffResult::default()
        };
        let cut = Patch::of(reply(Some("@@ -1 +1,9 @@\n+a\n+hal"), true)).unwrap();
        assert_eq!((&*cut.text, cut.cut), ("@@ -1 +1,9 @@\n+a\n", true));
        let whole = Patch::of(reply(Some("+a"), false)).unwrap();
        assert_eq!((&*whole.text, whole.cut), ("+a", false));
        assert!(Patch::of(reply(None, false)).is_none(), "a binary file");
    }

    fn list(task: &str, head: &str, files: Vec<ChangedFile>) -> DiffResult {
        DiffResult {
            task_id: task.into(),
            head: Some(head.into()),
            files,
            ..DiffResult::default()
        }
    }

    #[test]
    fn a_kept_patch_is_stale_once_the_files_line_or_the_head_moves() {
        let mut p = Patches::default();
        let d = list("t", "h1", vec![file("a.rs", 1)]);
        p.put("t", "a.rs", sig_in(&d, "a.rs"), patch("patch"));
        assert!(p.fresh("t", "a.rs", sig_in(&d, "a.rs").as_ref()).is_some());
        let more = list("t", "h1", vec![file("a.rs", 2)]);
        assert!(
            p.fresh("t", "a.rs", sig_in(&more, "a.rs").as_ref())
                .is_none()
        );
        let moved = list("t", "h2", vec![file("a.rs", 1)]);
        assert!(
            p.fresh("t", "a.rs", sig_in(&moved, "a.rs").as_ref())
                .is_none()
        );
        assert!(p.fresh("u", "a.rs", sig_in(&d, "a.rs").as_ref()).is_none());
    }

    #[test]
    fn a_list_queues_what_is_missing_or_stale_in_order_capped_without_binaries() {
        let mut p = Patches::default();
        let mut files: Vec<ChangedFile> = (0..PREFETCH_MAX + 5)
            .map(|i| file(&format!("f{i}.rs"), 1))
            .collect();
        files[1].binary = true;
        let d = list("t", "h", files);
        p.put("t", "f0.rs", sig_in(&d, "f0.rs"), patch("x"));
        p.plan(&d);
        p.unqueue("t", "f3.rs");
        let mut got = Vec::new();
        while let Some((_, path)) = p.take_next() {
            got.push(path);
        }
        assert_eq!(got.first().map(String::as_str), Some("f2.rs"));
        assert!(
            !got.iter()
                .any(|f| f == "f0.rs" || f == "f1.rs" || f == "f3.rs")
        );
        assert_eq!(got.len(), PREFETCH_MAX - 1);
        // Another node's list replaces the queue: the person left this one.
        p.plan(&d);
        p.plan(&list("u", "h", vec![file("b.rs", 1)]));
        assert_eq!(p.take_next(), Some(("u".into(), "b.rs".into())));
        assert_eq!(p.take_next(), None);
    }

    #[test]
    fn the_oldest_nodes_patches_go_first_past_the_cap() {
        let mut p = Patches::default();
        let sig: Option<Sig> = None;
        for i in 0..super::super::patches::KEEP_MAX {
            p.put("old", &format!("{i}"), sig.clone(), patch("x"));
        }
        p.put("new", "a", sig.clone(), patch("y"));
        assert!(p.fresh("old", "0", None).is_none());
        assert!(p.fresh("new", "a", None).is_some());
    }
}
