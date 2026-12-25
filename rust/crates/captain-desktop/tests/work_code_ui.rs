//! Headless tests of the 工作区 tab with the task's code beside the terminal (Luke 12/24).
#![cfg(any(target_os = "macos", captain_desktop_linux))]
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod support;

use captain_desktop::app::routes::{Route, TaskTab};
use captain_desktop::store::model::{Data, Run};
use captain_desktop::views::code::list_edge::ListSize;
use captain_desktop::views::code::list_size;
use gpui_kit::test::{TestEventExt as _, TestWindowExt as _};
use gpui_kit::{MouseButton, Pixels, Point, Size, TestAppContext, point, px};
use serde_json::{Value, json};

const PATCH: &str = "diff --git a/src/a.rs b/src/a.rs\n--- a/src/a.rs\n+++ b/src/a.rs\n@@ -1,2 +1,2 @@\n keep\n-old\n+new\n";

fn data() -> Data {
    let mut d = support::sample();
    d.runs.insert(
        "r_1".into(),
        Run {
            id: "r_1".into(),
            task_id: Some("t_a".into()),
            state: "exited".into(),
            ended_at: Some("2026-12-20T08:00:00Z".into()),
            ..Run::default()
        },
    );
    if let Some(n) = d.nodes.iter_mut().find(|n| n.id == "t_a") {
        n.current_run_id = Some("r_1".into());
    }
    d
}

fn diff(files: usize, path: Option<&str>) -> Value {
    let files: Vec<Value> = ["src/a.rs", "src/b.rs", "src/a_test.rs"][..files]
        .iter()
        .map(|p| {
            json!({"path": p, "oldPath": null, "status": "modified", "additions": 1,
                "deletions": 1, "binary": false, "tasks": ["t_a"]})
        })
        .collect();
    json!({"taskId": "t_a", "view": "worktree", "base": null, "head": null, "truncated": false,
        "note": null, "patch": path.map(|_| PATCH), "files": files, "pending": [], "overlaps": []})
}

fn open(cx: &mut TestAppContext, files: usize, width: f32) -> support::TestApp {
    open_with(cx, files, width, json!({}))
}

fn open_with(
    cx: &mut TestAppContext,
    files: usize,
    width: f32,
    threads: Value,
) -> support::TestApp {
    let app = support::open_wide(cx, data(), width);
    cx.update(|cx| {
        app.store.update(cx, |s, _| {
            s.answer_with(move |method, params| {
                Ok(match method {
                    "code.diff" => diff(files, params["path"].as_str()),
                    "comment.list" => threads.clone(),
                    _ => json!({}),
                })
            });
        });
    });
    app.go(cx, Route::task("t_a"));
    app.window(cx, |_, _| ());
    app
}

fn lists(app: &support::TestApp, cx: &mut TestAppContext) -> usize {
    app.calls(cx)
        .iter()
        .filter(|c| c.method == "code.diff" && c.params == json!({"taskId": "t_a"}))
        .count()
}

#[gpui_kit::test]
fn the_first_change_is_open_beside_the_terminal(cx: &mut TestAppContext) {
    let app = open(cx, 2, 1280.);
    app.window(cx, |w, _| {
        assert_eq!(w.find("side-code").label(), Some("代码 2"));
        assert_eq!(w.find("side-code").selected(), Some(true));
        let (term, code) = (w.find("term-pane").bounds(), w.find("code-diff").bounds());
        assert!(term.right() <= code.left(), "{term:?} {code:?}");
        assert!(term.size.width >= px(300.) && code.size.width >= px(400.));
        // The files are over the diff, which starts unified in a column this wide.
        assert!(w.find(("code-row", 1usize)).bounds().bottom() <= code.top());
        assert_eq!(w.find("code-unified").selected(), Some(true));
        assert!(w.try_find("task-detail-scroll").is_none());
    });
    app.window(cx, |w, cx| w.click("side-details", cx));
    app.window(cx, |w, _| {
        assert!(w.try_find("task-detail-scroll").is_some());
        assert!(w.try_find("code-diff").is_none());
    });
}

/// Luke 12/24: a list of full paths, "make this a tree".
#[gpui_kit::test]
fn the_changed_files_stand_under_their_folders(cx: &mut TestAppContext) {
    let app = open(cx, 2, 1280.);
    app.window(cx, |w, _| {
        let dir = w.find(("code-dir", 0usize));
        assert_eq!(dir.label(), Some("src"));
        assert!(dir.bounds().bottom() <= w.find(("code-row", 0usize)).bounds().top());
        assert_eq!(w.find(("code-row", 1usize)).label(), Some("M src/b.rs"));
    });
    // A shut folder stays shut when its open file is read again, and the diff stays.
    app.window(cx, |w, cx| w.click(("code-dir", 0usize), cx));
    app.go(cx, Route::Home);
    app.go(cx, Route::task("t_a"));
    app.window(cx, |w, _| {
        assert!(w.try_find(("code-dir", 0usize)).is_some());
        assert!(w.try_find(("code-row", 0usize)).is_none());
        assert!(w.try_find("code-diff").is_some());
    });
    app.window(cx, |w, cx| w.click(("code-dir", 0usize), cx));
    app.window(cx, |w, _| {
        assert_eq!(w.find(("code-row", 0usize)).selected(), Some(true));
    });
}

/// Luke 12/24: "add a hide test file toggle".
#[gpui_kit::test]
fn test_files_can_be_hidden(cx: &mut TestAppContext) {
    let app = open(cx, 3, 1280.);
    let row = |w: &mut gpui_kit::Window, i: usize| {
        let row = w.try_find(("code-row", i))?;
        Some(row.label()?.to_owned())
    };
    app.window(cx, |w, cx| {
        assert_eq!(w.find("code-hide-tests").label(), Some("隐藏测试文件"));
        assert_eq!(row(w, 1).as_deref(), Some("M src/a_test.rs"));
        w.click(("code-row", 1usize), cx);
    });
    // The open test's diff goes with it, and what is hidden stays counted.
    app.window(cx, |w, cx| w.click("code-hide-tests", cx));
    app.window(cx, |w, _| {
        let switch = w.find("code-hide-tests");
        assert_eq!(switch.label(), Some("已隐藏测试文件：1"));
        assert_eq!(switch.selected(), Some(true));
        assert_eq!(w.find("side-code").label(), Some("代码 3"));
        assert_eq!(w.find(("code-row", 0usize)).selected(), Some(true));
        assert_eq!(row(w, 1).as_deref(), Some("M src/b.rs"));
        assert_eq!(row(w, 2), None);
    });
    app.window(cx, |w, cx| w.click("code-hide-tests", cx));
    app.window(cx, |w, _| assert!(row(w, 2).is_some()));
}

/// Exploratory TQ79 (12/24): the comments went with the file, and so did the agent's answers.
#[gpui_kit::test]
fn a_test_with_comments_is_not_hidden(cx: &mut TestAppContext) {
    let threads = json!({"threads": [{"id": "ct_1", "field": "code", "quote": "new",
        "state": "open", "comments": [{"author": "user", "body": "why"}],
        "code": {"path": "src/a_test.rs", "side": "new", "line": 2, "endLine": 2}}]});
    let app = open_with(cx, 3, 1280., threads);
    app.window(cx, |w, cx| w.click("code-hide-tests", cx));
    app.window(cx, |w, _| {
        let row = w.find(("code-row", 1usize));
        assert_eq!(row.label(), Some("M src/a_test.rs"));
        let switch = w.find("code-hide-tests");
        assert_eq!(switch.label(), Some("已隐藏测试文件：0"));
    });
}

#[gpui_kit::test]
fn without_tests_there_is_nothing_to_hide(cx: &mut TestAppContext) {
    let app = open(cx, 2, 1280.);
    app.window(cx, |w, _| assert!(w.try_find("code-hide-tests").is_none()));
}

/// The 代码 tab is the same view with the room to put the list at the left.
#[gpui_kit::test]
fn the_code_tab_keeps_the_open_file_and_has_its_own_mode(cx: &mut TestAppContext) {
    let app = open(cx, 2, 1280.);
    app.window(cx, |w, cx| w.click(("code-row", 1usize), cx));
    app.window(cx, |w, cx| w.click("tab-code", cx));
    for _ in 0..2 {
        app.window(cx, |_, _| ());
    }
    app.window(cx, |w, _| {
        let (row, code) = (
            w.find(("code-row", 1usize)).bounds(),
            w.find("code-diff").bounds(),
        );
        assert!(row.right() <= code.left());
        assert_eq!(w.find("code-split").selected(), Some(true));
    });
    app.window(cx, |w, cx| w.click("tab-work", cx));
    for _ in 0..2 {
        app.window(cx, |_, _| ());
    }
    app.window(cx, |w, _| {
        assert_eq!(w.find("code-unified").selected(), Some(true));
    });
}

#[gpui_kit::test]
fn a_task_without_changes_shows_its_details(cx: &mut TestAppContext) {
    let app = open(cx, 0, 1280.);
    app.window(cx, |w, _| {
        assert_eq!(w.find("side-details").selected(), Some(true));
        assert!(w.try_find("task-detail-scroll").is_some());
    });
}

#[gpui_kit::test]
fn a_narrow_window_starts_with_the_details(cx: &mut TestAppContext) {
    let app = open(cx, 2, 860.);
    app.window(cx, |w, _| {
        assert_eq!(w.find("side-details").selected(), Some(true));
        assert_eq!(w.find("side-code").label(), Some("代码 2"));
    });
}

#[gpui_kit::test]
fn a_task_without_a_repository_has_no_code_side(cx: &mut TestAppContext) {
    let mut d = data();
    for n in &mut d.nodes {
        n.no_repo = true;
    }
    let app = support::open(cx, d);
    app.go(cx, Route::task("t_a"));
    app.window(cx, |w, _| {
        assert!(w.try_find("side-code").is_none());
        assert!(w.try_find("task-detail-scroll").is_some());
    });
    assert_eq!(lists(&app, cx), 0);
}

/// Up to eight task pages are kept: one nobody looks at must not run git at every event.
#[gpui_kit::test]
fn a_page_that_was_left_reads_no_code_until_it_is_back(cx: &mut TestAppContext) {
    let app = open(cx, 2, 1280.);
    let first = lists(&app, cx);
    for away in [
        Route::Settings,
        Route::Task {
            id: "t_a".into(),
            tab: TaskTab::Plan,
        },
    ] {
        app.go(cx, away);
        let before = lists(&app, cx);
        let mut d = data();
        d.bumps.insert("task".into(), before as u64 + 1);
        app.set_data(cx, d);
        support::wait(cx, 6000);
        assert_eq!(lists(&app, cx), before);
        app.go(cx, Route::task("t_a"));
        app.window(cx, |_, _| ());
        assert!(lists(&app, cx) > before);
    }
    assert!(first >= 1);
}

fn drag(app: &support::TestApp, cx: &mut TestAppContext, id: &'static str, by: Point<Pixels>) {
    let at = app.window(cx, |w, _| w.find(id).bounds().center());
    app.window(cx, |w, cx| w.pointer_down(at, MouseButton::Left, cx));
    for part in [0.2, 0.6, 1.] {
        let to = at + point(by.x * part, by.y * part);
        app.window(cx, |w, cx| {
            w.pointer_move(to, Some(MouseButton::Left), cx);
        });
    }
    app.window(cx, |w, cx| w.pointer_up(at + by, MouseButton::Left, cx));
    app.window(cx, |_, _| ());
}

fn size(app: &support::TestApp, cx: &mut TestAppContext, id: &'static str) -> Size<Pixels> {
    app.window(cx, |w, _| w.find(id).bounds().size)
}

fn near(a: Pixels, b: Pixels) -> bool {
    (a - b).abs() < px(6.)
}

/// Luke 12/25: "这块的大小没法儿调整".
#[gpui_kit::test]
fn the_line_under_the_files_drags_and_is_kept(cx: &mut TestAppContext) {
    let app = open(cx, 3, 1280.);
    let dir = tempfile::tempdir().unwrap();
    let file = list_size::path(dir.path());
    cx.update(|cx| cx.set_global(ListSize::kept_in(file.clone())));
    let first = size(&app, cx, "code-files").height;
    let diff = size(&app, cx, "code-diff").height;
    drag(&app, cx, "code-list-edge", point(px(0.), px(120.)));
    let high = size(&app, cx, "code-files").height;
    assert!(near(high, first + px(120.)), "{first} {high}");
    assert!(near(size(&app, cx, "code-diff").height, diff - px(120.)));
    let kept = list_size::load(&file);
    assert!(kept.over.is_some() && kept.left.is_none(), "{kept:?}");

    // The whole repository has the line at the same place.
    app.window(cx, |w, cx| w.click("code-mode-repo", cx));
    app.window(cx, |_, _| ());
    assert!(near(size(&app, cx, "repo-list").height, high));
    app.window(cx, |w, cx| w.click("code-mode-changes", cx));

    // At the next start three files take no more room than they need.
    cx.update(|cx| cx.set_global(ListSize::kept_in(file.clone())));
    app.go(cx, Route::Home);
    app.go(cx, Route::task("t_a"));
    assert!(near(size(&app, cx, "code-files").height, first));

    // Far past the end: the diff keeps some lines.
    drag(&app, cx, "code-list-edge", point(px(0.), px(2000.)));
    assert!(size(&app, cx, "code-diff").height > px(40.));
    app.window(cx, |w, cx| w.double_click("code-list-edge", cx));
    assert!(near(size(&app, cx, "code-files").height, first));
    assert_eq!(list_size::load(&file), list_size::Size::default());
}

#[gpui_kit::test]
fn the_line_beside_the_files_drags_too(cx: &mut TestAppContext) {
    let app = open(cx, 2, 1280.);
    app.window(cx, |w, cx| w.click("tab-code", cx));
    app.window(cx, |_, _| ());
    let first = size(&app, cx, "code-files").width;
    drag(&app, cx, "code-list-edge", point(px(150.), px(0.)));
    let wide = size(&app, cx, "code-files").width;
    assert!(near(wide, first + px(150.)), "{first} {wide}");
    app.window(cx, |w, cx| w.double_click("code-list-edge", cx));
    assert!(near(size(&app, cx, "code-files").width, first));
}

#[gpui_kit::test]
fn the_width_beside_the_terminal_stays_on_another_tab(cx: &mut TestAppContext) {
    let app = open(cx, 2, 1280.);
    let first = size(&app, cx, "code-files").width;
    drag(&app, cx, "task-work-edge", point(px(-100.), px(0.)));
    let wide = size(&app, cx, "code-files").width;
    assert!(near(wide, first + px(100.)), "{first} {wide}");
    app.window(cx, |w, cx| w.click("tab-code", cx));
    app.window(cx, |w, cx| w.click("tab-work", cx));
    app.window(cx, |_, _| ());
    assert!(near(size(&app, cx, "code-files").width, wide));
    app.window(cx, |w, cx| w.double_click("task-work-edge", cx));
    app.window(cx, |_, _| ());
    assert!(near(size(&app, cx, "code-files").width, first));
}
