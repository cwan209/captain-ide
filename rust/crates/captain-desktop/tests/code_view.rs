//! Headless tests of the code tab: files of the node, one file's diff, a subtask not merged yet,
//! and a task without a repository.
#![cfg(any(target_os = "macos", captain_desktop_linux))]
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod support;

use captain_desktop::app::routes::{Route, TaskTab};
use captain_desktop::views::code::view::CodeView;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{
    AppContext as _, Context, Entity, Global, TestAppContext, Window, WindowHandle, base::Root, px,
    size,
};
use serde_json::{Value, json};

/// The view under test, for asking it things no element shows.
struct Shown(Entity<CodeView>);
impl Global for Shown {}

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
            cx.set_global(Shown(view.clone()));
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

fn editor_target(cx: &mut TestAppContext) -> Option<(String, Option<u32>)> {
    cx.update(|cx| cx.global::<Shown>().0.clone().read(cx).editor_target(cx))
}

#[gpui_kit::test]
fn the_page_can_ask_which_file_to_open_in_the_editor(cx: &mut TestAppContext) {
    let (_app, h) = open(cx, "tree");
    assert_eq!(editor_target(cx), None);
    with(cx, h, |w, cx| w.click(("code-row", 0usize), cx));
    let (file, line) = editor_target(cx).unwrap();
    assert_eq!(file, "src/a.rs");
    // Not scrolled: the first change, line 2.
    assert_eq!(line, Some(2));
    // The page has the one editor button; the diff keeps only its view switch.
    with(cx, h, |w, _| assert!(w.try_find("code-editor").is_none()));
}

#[gpui_kit::test]
fn both_diff_views_are_named_and_the_current_one_is_marked(cx: &mut TestAppContext) {
    let (_app, h) = open(cx, "tree");
    with(cx, h, |w, _| assert!(w.try_find("code-split").is_none()));
    with(cx, h, |w, cx| w.click(("code-row", 0usize), cx));
    with(cx, h, |w, _| {
        assert_eq!(w.find("code-split").selected(), Some(true));
        assert_eq!(w.find("code-unified").selected(), Some(false));
    });
    with(cx, h, |w, cx| w.click("code-unified", cx));
    with(cx, h, |w, _| {
        assert_eq!(w.find("code-split").selected(), Some(false));
        assert_eq!(w.find("code-unified").selected(), Some(true));
    });
}

fn list_asks(app: &support::TestApp, cx: &mut TestAppContext) -> usize {
    let list = json!({"taskId": "t_a"});
    app.calls(cx)
        .iter()
        .filter(|c| c.method == "code.diff" && c.params == list)
        .count()
}

/// A restored task's files come back just after its own event (Mac mini 12/22): the event that
/// follows within the pause must still bring the list up to date.
#[gpui_kit::test]
fn an_event_right_after_the_last_ask_is_not_missed(cx: &mut TestAppContext) {
    let (app, _h) = open(cx, "tree");
    assert_eq!(list_asks(&app, cx), 1);
    for n in 1..=3 {
        let mut d = support::sample();
        d.bumps.insert("task".into(), n);
        app.set_data(cx, d);
    }
    assert_eq!(list_asks(&app, cx), 1, "not once per event");
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(4));
    cx.run_until_parked();
    assert_eq!(list_asks(&app, cx), 2);
}

/// Files can change with no event at all: opening the tab, or "look at the changes" with the tab
/// open already, asks again.
#[gpui_kit::test]
fn opening_the_code_tab_asks_for_the_list_again(cx: &mut TestAppContext) {
    let app = support::open(cx, support::sample());
    let to = |tab| Route::Task {
        id: "t_a".into(),
        tab,
    };
    app.go(cx, to(TaskTab::Code));
    app.window(cx, |_, _| ());
    let first = list_asks(&app, cx);
    assert!(first >= 1);
    app.go(cx, to(TaskTab::Work));
    app.go(cx, to(TaskTab::Code));
    assert_eq!(list_asks(&app, cx), first + 1);
    cx.update(|cx| captain_desktop::app::nav::look(to(TaskTab::Code), cx));
    cx.run_until_parked();
    assert_eq!(list_asks(&app, cx), first + 2);
}
