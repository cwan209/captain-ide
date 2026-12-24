//! Headless tests of the task tree in the real frame on a fake store.
#![cfg(any(target_os = "macos", captain_desktop_linux))]
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod support;

use std::time::Duration;

use captain_desktop::app::routes::{Route, TaskTab};
use captain_desktop::store::model::{Data, Dep};
use captain_desktop::ui::text_size;
use gpui_kit::test::{TestEventExt as _, TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{Bounds, MouseButton, Pixels, ScrollDelta, TestAppContext, point, px};
use support::{TestApp, node};

/// 找原因 then 改代码, which has two subtasks of its own; the second waits for the person.
fn nested() -> Data {
    let mut d = support::sample();
    d.nodes = vec![
        node("t_root", None, "修好登录", "running"),
        node("t_why", Some("t_root"), "找原因", "running"),
        node("t_fix", Some("t_root"), "改代码", "running"),
        node("t_a", Some("t_fix"), "加重试", "running"),
        node("t_c", Some("t_fix"), "加提示", "todo"),
    ];
    d.deps = vec![Dep {
        blocker_id: "t_why".into(),
        blocked_id: "t_fix".into(),
        ..Default::default()
    }];
    d
}

fn at(id: &str) -> Route {
    Route::Task {
        id: id.into(),
        tab: TaskTab::Tree,
    }
}

/// Lets what moves arrive.
fn settle(app: &TestApp, cx: &mut TestAppContext) {
    for _ in 0..90 {
        app.window(cx, |_, _| {});
        cx.executor().advance_clock(Duration::from_millis(16));
    }
}

fn open(cx: &mut TestAppContext, width: f32, id: &str) -> TestApp {
    let app = support::open_wide(cx, nested(), width);
    app.go(cx, at(id));
    settle(&app, cx);
    app
}

fn place(app: &TestApp, cx: &mut TestAppContext, id: &'static str) -> Bounds<Pixels> {
    app.window(cx, |w, _| w.find(id).bounds())
}

fn shows(app: &TestApp, cx: &mut TestAppContext, id: &'static str) -> bool {
    app.window(cx, |w, _| w.try_find(id).is_some())
}

#[gpui_kit::test]
fn every_subtask_stands_beside_the_main_task_the_one_that_waits_below(cx: &mut TestAppContext) {
    let app = open(cx, 1280., "t_root");
    let (why, fix, root) = (
        place(&app, cx, "node-t_why"),
        place(&app, cx, "node-t_fix"),
        place(&app, cx, "node-t_root"),
    );
    assert!(root.right() < why.left() && why.left() == fix.left());
    assert!(why.bottom() < fix.top());
    // Shut: what is inside does not show, but that it waits for the person does.
    assert!(!shows(&app, cx, "node-t_a"));
    let mut data = nested();
    data.nodes
        .push(node("t_doc", Some("t_root"), "改文档", "draft"));
    app.set_data(cx, data);
    settle(&app, cx);
    app.window(cx, |w, _| assert!(w.find_by_label("改文档 草稿").visible()));
}

#[gpui_kit::test]
fn a_narrow_window_has_the_main_task_at_the_top(cx: &mut TestAppContext) {
    let app = open(cx, 820., "t_root");
    let (why, fix, root) = (
        place(&app, cx, "node-t_why"),
        place(&app, cx, "node-t_fix"),
        place(&app, cx, "node-t_root"),
    );
    assert!(root.bottom() < why.top() && why.bottom() < fix.top());
    assert!(root.left() < why.left());
}

#[gpui_kit::test]
fn subtasks_open_in_place_and_shut_again(cx: &mut TestAppContext) {
    let app = open(cx, 1280., "t_root");
    let card = place(&app, cx, "node-t_fix");
    app.window(cx, |w, cx| w.click("open-t_fix", cx));
    // On its way: they come out of the card and do not jump.
    app.window(cx, |_, _| {});
    let early = place(&app, cx, "node-t_a");
    assert!((early.center().x - card.center().x).abs() < px(80.));
    settle(&app, cx);
    let large = place(&app, cx, "node-t_fix");
    assert!(large.right() < place(&app, cx, "node-t_a").left());
    // The way back is on screen, and leads back.
    app.window(cx, |w, cx| {
        assert!(w.find("tree-look-t_fix").visible());
        w.click("tree-look-all", cx);
    });
    settle(&app, cx);
    assert!(!shows(&app, cx, "tree-path"));
    assert!(place(&app, cx, "node-t_fix").size.width < large.size.width);
    app.window(cx, |w, cx| w.click("shut-t_fix", cx));
    settle(&app, cx);
    assert!(!shows(&app, cx, "node-t_a"));
    app.window(cx, |w, cx| w.click("tree-open-all", cx));
    settle(&app, cx);
    assert!(shows(&app, cx, "node-t_a"));
}

#[gpui_kit::test]
fn a_draft_shows_all_its_layers_until_the_person_shuts_one(cx: &mut TestAppContext) {
    let mut data = nested();
    for n in &mut data.nodes {
        (n.phase, n.display_state) = ("draft".into(), "draft".into());
    }
    let app = support::open_wide(cx, data.clone(), 1280.);
    app.go(cx, at("t_root"));
    settle(&app, cx);
    assert!(place(&app, cx, "node-t_fix").right() < place(&app, cx, "node-t_a").left());
    app.window(cx, |w, cx| w.click("shut-t_fix", cx));
    settle(&app, cx);
    // Its leader splits another one meanwhile: that opens, the shut one stays shut.
    data.nodes
        .push(node("t_log", Some("t_why"), "看日志", "draft"));
    app.set_data(cx, data);
    settle(&app, cx);
    assert!(shows(&app, cx, "node-t_log") && !shows(&app, cx, "node-t_a"));
}

#[gpui_kit::test]
fn a_click_shows_the_details_and_a_double_click_opens(cx: &mut TestAppContext) {
    let app = open(cx, 1280., "t_root");
    assert!(!shows(&app, cx, "tree-panel"), "nothing is chosen yet");
    app.window(cx, |w, cx| w.click("node-t_fix", cx));
    settle(&app, cx);
    let (panel, card) = (place(&app, cx, "tree-panel"), place(&app, cx, "node-t_fix"));
    assert!(card.right() < panel.left(), "the details cover the card");
    // What waits below can be answered right here.
    assert!(shows(&app, cx, "task-asks"));
    let beside = place(&app, cx, "tree-canvas").bottom_left() + point(px(20.), px(-20.));
    app.window(cx, |w, cx| {
        w.pointer_down(beside, MouseButton::Left, cx);
        w.pointer_up(beside, MouseButton::Left, cx);
    });
    assert!(!shows(&app, cx, "tree-panel"));
    // One with subtasks opens in place, any other one its page.
    app.window(cx, |w, cx| w.double_click("node-t_fix", cx));
    settle(&app, cx);
    assert_eq!(app.route(cx), at("t_root"));
    app.window(cx, |w, cx| w.double_click("node-t_c", cx));
    assert_eq!(app.route(cx), Route::task("t_c"));
}

#[gpui_kit::test]
fn a_task_deep_inside_is_shown_with_everything_above_it_opened(cx: &mut TestAppContext) {
    let app = open(cx, 1280., "t_root");
    // From its own page, and again while the tree is up already.
    app.go(cx, Route::task("t_c"));
    app.window(cx, |w, cx| w.click("task-tree", cx));
    settle(&app, cx);
    assert_eq!(app.route(cx), at("t_root"));
    assert!(shows(&app, cx, "node-t_c") && shows(&app, cx, "tree-panel"));
}

#[gpui_kit::test]
fn a_dot_runs_once_from_a_task_that_just_got_done(cx: &mut TestAppContext) {
    let app = open(cx, 1280., "t_root");
    assert!(!shows(&app, cx, "tree-dot-0"));
    let mut data = nested();
    data.nodes[1].display_state = "done".into();
    app.set_data(cx, data.clone());
    let start = place(&app, cx, "tree-dot-0").center();
    let why = place(&app, cx, "node-t_why");
    assert!(start.x < why.right() + px(12.) && start.y < why.bottom() + px(20.));
    settle(&app, cx);
    assert!(!shows(&app, cx, "tree-dot-0"));
    // Never again for the same task: neither a later change nor coming back replays it.
    app.set_data(cx, data);
    app.go(cx, Route::Home);
    app.go(cx, at("t_root"));
    assert!(!shows(&app, cx, "tree-dot-0"));
}

#[gpui_kit::test]
fn the_picture_moves_with_the_wheel_and_a_drag_is_no_click(cx: &mut TestAppContext) {
    let app = open(cx, 1280., "t_root");
    let before = place(&app, cx, "node-t_why");
    let middle = before.center();
    app.window(cx, |w, cx| {
        w.scroll(
            "tree-canvas",
            ScrollDelta::Pixels(point(px(30.), px(-20.))),
            cx,
        );
    });
    // At once, with no lag behind the fingers.
    assert_eq!(
        place(&app, cx, "node-t_why").origin,
        before.origin + point(px(30.), px(-20.))
    );
    let to = middle + point(px(90.), px(40.));
    app.window(cx, |w, cx| {
        w.pointer_down(middle, MouseButton::Left, cx);
        w.pointer_move(to, Some(MouseButton::Left), cx);
        w.pointer_up(to, MouseButton::Left, cx);
    });
    let after = place(&app, cx, "node-t_why");
    assert_eq!(after.origin, before.origin + point(px(120.), px(20.)));
    assert!(!shows(&app, cx, "tree-panel"));
}

#[gpui_kit::test]
fn keys_work_as_soon_as_it_opens(cx: &mut TestAppContext) {
    let app = open(cx, 1280., "t_root");
    // The main task first, then into its parts (#663: nothing until a click).
    for key in ["right", "right", "down"] {
        app.window(cx, |w, cx| w.press(key, cx));
    }
    app.window(cx, |w, cx| w.press("space", cx));
    settle(&app, cx);
    assert!(shows(&app, cx, "node-t_a"));
    let wide = place(&app, cx, "node-t_fix").size.width;
    app.window(cx, |w, cx| w.press("-", cx));
    settle(&app, cx);
    assert!(place(&app, cx, "node-t_fix").size.width < wide);
    // Away and back: it takes them again.
    app.go(cx, Route::Home);
    app.go(cx, at("t_root"));
    app.window(cx, |_, _| {});
    app.window(cx, |w, cx| w.press("f", cx));
    settle(&app, cx);
    assert!(!shows(&app, cx, "tree-path"));
}

#[gpui_kit::test]
fn the_task_menu_runs_its_calls_and_says_what_happened(cx: &mut TestAppContext) {
    let app = support::open(cx, support::sample());
    app.go(cx, at("t_root"));
    app.window(cx, |_, _| {});
    app.window(cx, |w, cx| w.right_click("node-t_b", cx));
    app.window(cx, |w, cx| support::click_label(w, "启动运行", cx));
    // The page's own reads came first.
    let last = |cx: &mut TestAppContext| app.calls(cx).pop().unwrap();
    let call = last(cx);
    assert_eq!(call.method, "run.start");
    assert_eq!(call.params["taskId"], "t_b");
    app.window(cx, |w, _| {
        assert_eq!(w.find("task-notice").label(), Some("已启动「写测试」"));
    });
    // A form opens right here, as on the task page, and its calls run from here.
    app.window(cx, |w, cx| w.right_click("node-t_b", cx));
    app.window(cx, |w, cx| support::click_label(w, "加子任务…", cx));
    assert_eq!(app.route(cx), at("t_root"));
    app.window(cx, |w, cx| {
        w.click("form-title", cx);
        w.input("写文档", cx);
        w.click("form-ok", cx);
    });
    let call = last(cx);
    assert_eq!(call.params["parentId"], "t_b");
    assert_eq!(call.params["title"], "写文档");
    // The browser says it opened, as elsewhere (it used to open silently here).
    app.window(cx, |w, cx| w.right_click("node-t_b", cx));
    app.window(cx, |w, cx| support::click_label(w, "打开浏览器", cx));
    support::assert_browser_opened(&app, "task-notice", "t_b", cx);
    // It goes after a while, as on Home, and the diagram doesn't move when it does.
    let at = app.window(cx, |w, _| w.find("node-t_b").bounds().origin);
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(9));
    cx.run_until_parked();
    app.window(cx, |w, _| {
        assert!(w.try_find("task-notice").is_none());
        assert_eq!(w.find("node-t_b").bounds().origin, at);
    });
}

#[gpui_kit::test]
fn a_tree_that_goes_away_leaves_the_page(cx: &mut TestAppContext) {
    let app = support::open(cx, support::sample());
    app.go(cx, at("t_root"));
    app.window(cx, |_, _| {});
    // Archived (the store's tree leaves archived tasks out): an empty diagram says nothing.
    app.set_data(cx, captain_desktop::store::model::Data::default());
    app.window(cx, |_, _| {});
    assert_eq!(app.route(cx), Route::Home);
}

#[gpui_kit::test]
fn the_tree_follows_the_text_size(cx: &mut TestAppContext) {
    let home = tempfile::tempdir().unwrap();
    let app = open(cx, 1600., "t_root");
    cx.update(|cx| text_size::install(text_size::path(home.path()), cx));
    let normal = place(&app, cx, "node-t_why");
    cx.update(|cx| text_size::set(text_size::larger(text_size::NORMAL), cx));
    settle(&app, cx);
    let grown = place(&app, cx, "node-t_why").size.width / normal.size.width;
    assert!((grown - 1.1).abs() < 0.02, "{grown}");
    cx.update(|cx| text_size::set(text_size::NORMAL, cx));
    settle(&app, cx);
    let back = place(&app, cx, "node-t_why").size.width / normal.size.width;
    assert!((back - 1.).abs() < 0.02, "{back}");
}

#[gpui_kit::test]
fn the_main_task_says_that_a_subtask_waits_for_the_person(cx: &mut TestAppContext) {
    let app = open(cx, 1280., "t_root");
    let said = |app: &TestApp, cx: &mut TestAppContext| {
        app.window(cx, |w, _| {
            w.find("node-t_root").label().unwrap_or_default().to_owned()
        })
    };
    assert_eq!(said(&app, cx), "修好登录 等你处理");
}

#[gpui_kit::test]
fn no_card_gets_under_the_buttons_however_the_tree_is_moved(cx: &mut TestAppContext) {
    let home = tempfile::tempdir().unwrap();
    let app = open(cx, 900., "t_root");
    cx.update(|cx| text_size::install(text_size::path(home.path()), cx));
    app.window(cx, |w, cx| w.click("tree-open-all", cx));
    for size in [text_size::NORMAL, 140] {
        cx.update(|cx| text_size::set(size, cx));
        settle(&app, cx);
        // Cards show only inside the canvas, and that starts below the buttons.
        let (bar, canvas) = (place(&app, cx, "tree-bar"), place(&app, cx, "tree-canvas"));
        assert!(bar.bottom() <= canvas.top(), "{size}: {bar:?} {canvas:?}");
        let fit = place(&app, cx, "tree-fit");
        assert!(bar.contains(&fit.origin) && bar.contains(&fit.bottom_right()));
        assert!(place(&app, cx, "node-t_root").top() >= canvas.top());
    }
    // The way to a task looked at stands beside them.
    app.window(cx, |w, cx| w.click("tree-open-all", cx));
    app.window(cx, |w, cx| w.click("open-t_fix", cx));
    settle(&app, cx);
    let (path, canvas) = (place(&app, cx, "tree-path"), place(&app, cx, "tree-canvas"));
    assert!(path.bottom() <= canvas.top());
}
