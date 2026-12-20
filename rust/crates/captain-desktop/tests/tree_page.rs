//! Headless tests of the task tree page in the real frame on a fake store.
#![cfg(any(target_os = "macos", captain_desktop_linux))]
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod support;

use captain_desktop::app::routes::Route;
use gpui_kit::TestAppContext;
use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};

#[gpui_kit::test]
fn the_page_draws_the_whole_tree_follows_pushes_and_opens_tasks(cx: &mut TestAppContext) {
    let app = support::open(cx, support::sample());
    app.go(cx, Route::Tree { id: "t_a".into() });
    // A second frame: the first one measures the area.
    app.window(cx, |_, _| {});
    app.window(cx, |w, _| {
        assert!(w.find("node-t_root").visible());
        assert!(w.find_by_label("加重试 等你处理").visible());
        assert!(w.find("node-t_b").bounds().top() > w.find("node-t_root").bounds().bottom());
    });
    let mut data = support::sample();
    data.nodes
        .push(support::node("t_c", Some("t_root"), "改文档", "draft"));
    app.set_data(cx, data);
    app.window(cx, |w, _| assert!(w.find_by_label("改文档 草稿").visible()));
    app.window(cx, |w, cx| w.double_click("node-t_b", cx));
    assert_eq!(app.route(cx), Route::task("t_b"));
}

#[gpui_kit::test]
fn the_task_menu_runs_its_calls_and_says_what_happened(cx: &mut TestAppContext) {
    let app = support::open(cx, support::sample());
    app.go(
        cx,
        Route::Tree {
            id: "t_root".into(),
        },
    );
    app.window(cx, |_, _| {});
    app.window(cx, |w, cx| w.right_click("node-t_b", cx));
    app.window(cx, |w, cx| support::click_label(w, "启动 run", cx));
    let calls = app.calls(cx);
    assert_eq!(calls.len(), 1, "{calls:?}");
    assert_eq!(calls[0].method, "run.start");
    assert_eq!(calls[0].params["taskId"], "t_b");
    app.window(cx, |w, _| {
        assert_eq!(w.find("tree-notice").label(), Some("已启动「写测试」"));
    });
    // A form opens on the task page, which owns it.
    app.window(cx, |w, cx| w.right_click("node-t_b", cx));
    app.window(cx, |w, cx| support::click_label(w, "加子任务…", cx));
    assert_eq!(app.route(cx), Route::task("t_b"));
}
