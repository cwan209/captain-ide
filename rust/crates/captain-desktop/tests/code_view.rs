//! Headless tests of the code tab: files of the node, one file's diff, a subtask not merged yet,
//! and a task without a repository.
#![cfg(any(target_os = "macos", captain_desktop_linux))]
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod support;

use captain_desktop::app::routes::{Route, TaskTab};
use captain_desktop::views::code::view::CodeView;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{
    AppContext as _, Context, TestAppContext, Window, WindowHandle, base::Root, px, size,
};
use serde_json::{Value, json};

const PATCH: &str = "diff --git a/src/a.rs b/src/a.rs\n--- a/src/a.rs\n+++ b/src/a.rs\n@@ -1,2 +1,2 @@\n keep\n-old\n+new\n";

fn file(path: &str) -> Value {
    json!({"path": path, "oldPath": null, "status": "modified", "additions": 1, "deletions": 1,
        "binary": false, "tasks": ["t_a"]})
}

fn diff(view: &str, path: Option<&str>) -> Value {
    json!({"taskId": "t_a", "view": view, "base": null, "head": null, "truncated": false,
        "note": null, "patch": path.map(|_| PATCH),
        "files": if view == "none" { json!([]) } else { json!([file("src/a.rs")]) },
        "pending": if view == "none" { json!([]) } else {
            json!([{"taskId": "t_b", "title": "写测试", "files": [file("tests/a.rs")]}]) },
        "overlaps": []})
}

fn open(cx: &mut TestAppContext, view: &'static str) -> (support::TestApp, WindowHandle<Root>) {
    let app = support::open(cx, support::sample());
    cx.update(|cx| {
        app.store.update(cx, |s, _| {
            s.answer_with(move |method, params| {
                Ok(match method {
                    "code.diff" => diff(view, params["path"].as_str()),
                    "code.tree" => {
                        json!({"root": {"kind": "worktree", "rev": null, "taskId": null},
                        "files": ["notes/todo.md"], "truncated": false})
                    }
                    "code.read" => {
                        json!({"root": {"kind": "worktree", "rev": null, "taskId": null},
                        "path": "notes/todo.md", "size": 5, "binary": false, "tooLarge": false,
                        "content": "- 买菜"})
                    }
                    _ => json!({}),
                })
            });
        });
    });
    let handle = cx.open_window(
        size(px(1000.), px(700.)),
        |window, cx: &mut Context<Root>| {
            let view = cx.new(|cx| CodeView::new("t_a", cx));
            Root::new(view, window, cx)
        },
    );
    cx.run_until_parked();
    (app, handle)
}

fn with<R>(
    cx: &mut TestAppContext,
    h: WindowHandle<Root>,
    f: impl FnOnce(&mut Window, &mut gpui_kit::App) -> R,
) -> R {
    let out = cx
        .update_window(h.into(), |_, w, cx| {
            w.render_frame(cx);
            f(w, cx)
        })
        .unwrap();
    cx.run_until_parked();
    out
}

#[gpui_kit::test]
fn a_file_opens_its_diff_and_an_unmerged_subtask_opens_that_task(cx: &mut TestAppContext) {
    let (app, h) = open(cx, "tree");
    with(cx, h, |w, _| {
        assert_eq!(w.find(("code-row", 0usize)).label(), Some("M src/a.rs"));
        assert_eq!(w.find(("code-row", 1usize)).label(), Some("⏳ 写测试"));
    });
    let before = app.calls(cx).len();
    with(cx, h, |w, cx| w.click(("code-row", 0usize), cx));
    // The file first, then the list again: the daemon answers in order.
    let params: Vec<Value> = app.calls(cx)[before..]
        .iter()
        .map(|c| c.params.clone())
        .collect();
    assert_eq!(
        params,
        vec![
            json!({"taskId": "t_a", "path": "src/a.rs"}),
            json!({"taskId": "t_a"})
        ]
    );
    with(cx, h, |w, _| assert!(w.try_find("code-diff").is_some()));
    with(cx, h, |w, cx| w.click(("code-row", 1usize), cx));
    assert_eq!(
        app.route(cx),
        Route::Task {
            id: "t_b".into(),
            tab: TaskTab::Code
        }
    );
}

#[gpui_kit::test]
fn a_task_without_a_repository_lists_and_reads_its_files(cx: &mut TestAppContext) {
    let (app, h) = open(cx, "none");
    with(cx, h, |w, _| {
        assert_eq!(w.find(("code-row", 0usize)).label(), Some("notes/todo.md"));
    });
    let before = app.calls(cx).len();
    with(cx, h, |w, cx| w.click(("code-row", 0usize), cx));
    let calls = app.calls(cx);
    // A click also lists the files again: they change outside Captain without task events.
    let methods: Vec<&str> = calls[before..].iter().map(|c| c.method.as_str()).collect();
    assert!(methods.contains(&"code.read"), "{methods:?}");
    assert!(methods.contains(&"code.tree"), "{methods:?}");
    with(cx, h, |w, _| assert!(w.try_find("code-text").is_some()));
}

#[gpui_kit::test]
fn files_are_fetched_ahead_so_a_click_shows_the_diff_at_once(cx: &mut TestAppContext) {
    let (app, h) = open(cx, "tree");
    // Fetched ahead once the list arrived, before any click.
    let ahead = app
        .calls(cx)
        .iter()
        .filter(|c| c.params == json!({"taskId": "t_a", "path": "src/a.rs"}))
        .count();
    assert_eq!(ahead, 1);
    // The click shows the kept patch in the same frame, before any reply is handled.
    let shown = cx
        .update_window(h.into(), |_, w, cx| {
            w.render_frame(cx);
            w.click(("code-row", 0usize), cx);
            w.render_frame(cx);
            w.try_find("code-diff").is_some()
        })
        .unwrap();
    assert!(shown);
    cx.run_until_parked();
    with(cx, h, |w, _| assert!(w.try_find("code-diff").is_some()));
}
