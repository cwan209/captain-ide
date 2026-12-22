//! Headless tests of the archive page in the real frame on a fake store.
#![cfg(any(target_os = "macos", captain_desktop_linux))]
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod support;

use captain_desktop::app::routes::Route;
use gpui_kit::TestAppContext;
use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
use serde_json::json;

fn daemon(method: &str, params: &serde_json::Value) -> serde_json::Value {
    let at = "2026-12-19T00:00:00Z";
    match method {
        "task.tree" if params["includeArchived"] == true => json!({"nodes": [
            {"id": "t_live", "title": "还在做", "displayState": "running"},
            {"id": "t_old", "title": "旧任务", "displayState": "done", "archivedAt": at},
            {"id": "t_kid", "title": "旧子任务", "parentId": "t_old", "displayState": "done", "archivedAt": at},
        ], "deps": []}),
        "task.delete" => json!({"tasks": 2, "runs": 1, "bytesFreed": 0,
            "dirtyWorktrees": [{"taskId": "t_kid", "path": "/w/t_kid", "files": ["README.md"]}],
            "unmergedBranches": ["b"], "openPrs": [], "repo": "/w/captain-ide"}),
        _ => json!({}),
    }
}

#[gpui_kit::test]
fn restore_and_two_step_delete(cx: &mut TestAppContext) {
    let app = support::open(cx, support::sample());
    cx.update(|cx| {
        app.store
            .update(cx, |s, _| s.answer_with(|m, p| Ok(daemon(m, p))));
    });
    app.go(cx, Route::Archive);
    app.window(cx, |w, _| {
        assert!(w.find_by_label("旧任务").visible());
        assert!(w.try_find_by_label("还在做").is_none());
    });
    app.window(cx, |w, cx| w.click("delete-t_old", cx));
    app.window(cx, |w, _| {
        let armed = w.find("armed-t_old").label().unwrap_or_default().to_owned();
        assert_eq!(
            armed,
            "会删掉 2 个任务（仓库 captain-ide）、1 次运行和它们的日志；注意：1 个任务有没提交的改动，会一起删掉，1 个分支未合并"
        );
        assert_eq!(
            w.find("armed-files-t_kid").label(),
            Some("旧子任务: README.md")
        );
    });
    let deletes = |app: &support::TestApp, cx: &mut TestAppContext| {
        app.calls(cx)
            .into_iter()
            .filter(|c| c.method == "task.delete")
            .collect::<Vec<_>>()
    };
    let first = deletes(&app, cx);
    assert_eq!(first.len(), 1);
    assert!(first[0].dry_run && !first[0].confirmed);
    app.window(cx, |w, cx| w.click("delete-t_old", cx));
    let both = deletes(&app, cx);
    assert_eq!(both.len(), 2);
    assert!(both[1].confirmed && !both[1].dry_run);
    assert_eq!(both[1].params["force"], true);
    app.window(cx, |w, _| {
        assert_eq!(
            w.find("archive-notice").label(),
            Some("已彻底删除「旧任务」")
        );
    });
    app.window(cx, |w, cx| w.click("restore-t_old", cx));
    let restored: Vec<_> = app
        .calls(cx)
        .into_iter()
        .filter(|c| c.method == "task.unarchive")
        .collect();
    assert_eq!(restored[0].params["id"], "t_old");
}
