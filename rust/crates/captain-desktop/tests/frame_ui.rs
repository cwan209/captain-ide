//! Headless tests of the app frame and the shared menu: real events through GPUI's test platform.
#![cfg(any(target_os = "macos", captain_desktop_linux))]
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod support;

use std::cell::Cell;
use std::rc::Rc;

use captain_desktop::app::nav::KEYS;
use captain_desktop::app::routes::{Route, TaskTab};
use captain_desktop::store::model::Restart;
use captain_desktop::ui::menu::{Menu, MenuExt as _};
use gpui_kit::component::Theme;
use gpui_kit::prelude::*;
use gpui_kit::test::{TestEventExt as _, TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{
    Context, MouseButton, TestAppContext, TestSupportExt as _, Window, base::Root, div, px, size,
};

#[gpui_kit::test]
fn home_crumbs_and_needs_you_navigate(cx: &mut TestAppContext) {
    let app = support::open(cx, support::sample());
    app.go(
        cx,
        Route::Task {
            id: "t_a".into(),
            tab: TaskTab::Plan,
        },
    );
    app.window(cx, |w, _| {
        assert_eq!(w.find("crumb-1").label(), Some("重写登录流程"));
        assert_eq!(w.find("needs-you").label(), Some("等你处理 1"));
    });
    // The parent crumb opens the main task, on its tree.
    let tree = Route::Task {
        id: "t_root".into(),
        tab: TaskTab::Tree,
    };
    app.window(cx, |w, cx| w.click("crumb-1", cx));
    assert_eq!(app.route(cx), tree);
    // ⌘0 (ctrl-0 off macOS) is Home from anywhere; ⌘[ goes back.
    app.window(cx, |w, cx| w.press(KEYS[0], cx));
    assert_eq!(app.route(cx), Route::Home);
    app.window(cx, |w, cx| w.press(KEYS[1], cx));
    assert_eq!(app.route(cx), tree);
    // The cards come to the page, not the other way round.
    app.window(cx, |w, _| assert!(w.try_find("tray").is_none()));
    app.window(cx, |w, cx| w.click("needs-you", cx));
    assert_eq!(app.route(cx), tree);
    app.window(cx, |w, _| assert!(w.try_find("tray").is_some()));
    // No asks: no red counter. Disconnected: the reason shows, in grey.
    let mut d = support::sample();
    d.loose_asks.clear();
    d.connected = false;
    d.error = Some("captaind is not running".into());
    app.set_data(cx, d);
    app.window(cx, |w, _| {
        assert_eq!(w.find("needs-you").label(), Some("没有等你的事"));
        assert_eq!(
            w.find("connection").label(),
            Some("未连接：Quoll 后台没在运行")
        );
    });
}

/// Safe mode starts no agents, and nothing on screen said so (12/23).
#[gpui_kit::test]
fn safe_mode_has_a_restart_button_in_the_bar(cx: &mut TestAppContext) {
    let app = support::open(cx, support::sample());
    app.window(cx, |w, _| assert!(w.try_find("safe-mode").is_none()));
    let mut d = support::sample();
    d.restart = Some(Restart::Crashed);
    app.set_data(cx, d);
    app.window(cx, |w, _| {
        assert_eq!(
            w.find("safe-mode").label(),
            Some("后台崩溃，任务已停：重启")
        );
    });
}

/// A new app on the daemon of the build before said nothing about it (12/24).
#[gpui_kit::test]
fn an_old_local_daemon_has_a_restart_button_in_the_bar(cx: &mut TestAppContext) {
    let mut d = support::sample();
    d.restart = Some(Restart::OldBuild);
    let app = support::open(cx, d);
    app.window(cx, |w, _| {
        assert_eq!(w.find("safe-mode").label(), Some("后台还是旧版：重启"));
    });
}

struct Row {
    picked: Vec<&'static str>,
}

impl Render for Row {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let menu = Rc::new(
            Menu::new()
                .item("stop", "停止", Some('s'))
                .separator()
                .item("delete", "删除", Some('d'))
                .confirm_with("确定删除？", "彻底删除"),
        );
        let this = cx.entity().downgrade();
        div().size_full().child(
            div()
                .id("row")
                .test_support()
                .w(px(200.))
                .h(px(30.))
                .child("任务行")
                .captain_menu(
                    menu,
                    Rc::new(move |id, _, cx| {
                        let _ = this.update(cx, |r, _| r.picked.push(id));
                    }),
                ),
        )
    }
}

#[gpui_kit::test]
fn menu_items_run_by_click_and_by_key(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let mut row = None;
    let handle = cx.open_window(
        size(px(600.), px(400.)),
        |window, cx: &mut Context<Root>| {
            let view = cx.new(|_| Row { picked: Vec::new() });
            row = Some(view.clone());
            Root::new(view, window, cx)
        },
    );
    let row = row.unwrap();
    cx.run_until_parked();
    let mut act = |f: &dyn Fn(&mut Window, &mut gpui_kit::App)| {
        cx.update_window(handle.into(), |_, w, cx| {
            w.render_frame(cx);
            f(w, cx);
        })
        .unwrap();
        cx.run_until_parked();
    };
    act(&|w, cx| w.right_click("row", cx));
    act(&|w, cx| support::click_label(w, "停止", cx));
    // The key works while the menu is open, and a confirm item asks first.
    act(&|w, cx| w.right_click("row", cx));
    act(&|w, cx| w.press("d", cx));
    act(&|w, _| assert!(w.try_find_by_label("确定删除？").is_some()));
    act(&|w, _| {
        assert!(
            w.try_find_by_label("取消").is_some(),
            "cancel button in Chinese"
        );
        assert!(
            w.try_find_by_label("彻底删除").is_some(),
            "the item's own OK text"
        );
        assert!(w.try_find_by_label("Cancel").is_none());
        assert!(w.try_find_by_label("OK").is_none());
    });
    // Enter does what the focus ring shows: it starts on 取消, and Tab goes to the other button.
    act(&|w, cx| w.press("enter", cx));
    act(&|w, _| assert!(w.try_find_by_label("确定删除？").is_none(), "closed"));
    act(&|_, cx| assert_eq!(row.read(cx).picked, ["stop"]));
    act(&|w, cx| w.right_click("row", cx));
    act(&|w, cx| w.press("d", cx));
    act(&|w, cx| w.press("tab", cx));
    act(&|w, cx| w.press("enter", cx));
    act(&|w, _| assert!(w.try_find_by_label("确定删除？").is_none(), "closed"));
    act(&|_, cx| assert_eq!(row.read(cx).picked, ["stop", "delete"]));
    // Space and the mouse press the button itself; Esc drops the question.
    for (keys, runs) in [
        (&["space"][..], 2),
        (&["tab", "space"], 3),
        (&["escape"], 3),
    ] {
        act(&|w, cx| w.right_click("row", cx));
        act(&|w, cx| w.press("d", cx));
        for key in keys {
            act(&|w, cx| w.press(key, cx));
        }
        act(&|w, _| assert!(w.try_find_by_label("确定删除？").is_none(), "{keys:?}"));
        act(&|_, cx| assert_eq!(row.read(cx).picked.len(), runs, "{keys:?}"));
    }
    act(&|w, cx| w.right_click("row", cx));
    act(&|w, cx| w.press("d", cx));
    act(&|w, cx| support::click_label(w, "彻底删除", cx));
    act(&|_, cx| assert_eq!(row.read(cx).picked.len(), 4));
}

/// A task row whose menu is made again on each use, as the sidebar's and the tree's are.
struct Changing {
    kids: Rc<Cell<u32>>,
    deleted: Rc<Cell<u32>>,
}

impl Render for Changing {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let (kids, deleted) = (Rc::clone(&self.kids), Rc::clone(&self.deleted));
        div().size_full().child(
            div()
                .id("row")
                .test_support()
                .w(px(200.))
                .h(px(30.))
                .child("任务行")
                .captain_menu_with(
                    Rc::new(move |_| {
                        let menu = Menu::new().item("delete", "删除", Some('d'));
                        Rc::new(menu.confirm_with(format!("删 {} 个？", kids.get()), "彻底删除"))
                    }),
                    Rc::new(move |_, _, _| deleted.set(deleted.get() + 1)),
                ),
        )
    }
}

/// "Delete X?" also deleted the subtask an agent added while the question was open.
#[gpui_kit::test]
fn a_question_that_changed_is_asked_again(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (kids, deleted) = (Rc::new(Cell::new(1)), Rc::new(Cell::new(0)));
    let view = Changing {
        kids: Rc::clone(&kids),
        deleted: Rc::clone(&deleted),
    };
    let handle = cx.open_window(
        size(px(600.), px(400.)),
        |window, cx: &mut Context<Root>| {
            let view = cx.new(|_| view);
            Root::new(view, window, cx)
        },
    );
    cx.run_until_parked();
    let mut act = |f: &dyn Fn(&mut Window, &mut gpui_kit::App)| {
        cx.update_window(handle.into(), |_, w, cx| {
            w.render_frame(cx);
            f(w, cx);
        })
        .unwrap();
        cx.run_until_parked();
    };
    for by_key in [true, false] {
        let before = deleted.get();
        act(&|w, cx| w.right_click("row", cx));
        act(&|w, cx| w.press("d", cx));
        let old = format!("删 {} 个？", kids.get());
        act(&|w, _| assert!(w.try_find_by_label(&old).is_some()));
        kids.set(kids.get() + 1);
        if by_key {
            act(&|w, cx| w.press("tab", cx));
            act(&|w, cx| w.press("enter", cx));
        } else {
            act(&|w, cx| support::click_label(w, "彻底删除", cx));
        }
        assert_eq!(deleted.get(), before, "not what was agreed to");
        let new = format!("刚刚有变化，请再看一次：删 {} 个？", kids.get());
        act(&|w, _| assert!(w.try_find_by_label(&new).is_some(), "{new}"));
        if by_key {
            act(&|w, cx| w.press("tab", cx));
            act(&|w, cx| w.press("enter", cx));
        } else {
            act(&|w, cx| support::click_label(w, "彻底删除", cx));
        }
        assert_eq!(deleted.get(), before + 1);
        act(&|w, _| assert!(w.try_find_by_label(&new).is_none(), "closed"));
    }
}

#[gpui_kit::test]
fn search_box_opens_a_task_and_new_task_has_a_key(cx: &mut TestAppContext) {
    let app = support::open(cx, support::sample());
    app.window(cx, |w, cx| {
        w.press(captain_desktop::app::shell::KEYS[1], cx);
    });
    app.window(cx, |w, _| {
        assert_eq!(
            w.find("palette-hit-0").label(),
            Some("重写登录流程"),
            "main tasks first"
        );
    });
    app.window(cx, |w, cx| w.input("加重", cx));
    app.window(cx, |w, _| {
        assert_eq!(w.find("palette-hit-0").label(), Some("加重试"));
    });
    app.window(cx, |w, cx| w.press("enter", cx));
    assert_eq!(app.route(cx), Route::task("t_a"));
    app.window(cx, |w, _| {
        assert!(w.try_find("palette-hit-0").is_none(), "closed");
    });
    app.window(cx, |w, cx| {
        w.press(captain_desktop::app::shell::KEYS[0], cx);
    });
    assert_eq!(app.route(cx), Route::NewTask);
    app.window(cx, |w, cx| {
        w.press(captain_desktop::app::shell::KEYS[3], cx);
    });
    assert_eq!(app.route(cx), Route::Settings);
}

/// No key opened the archive, the library or the connectors, and Tab does not reach their buttons.
#[gpui_kit::test]
fn the_search_box_finds_the_pages_too(cx: &mut TestAppContext) {
    let app = support::open(cx, support::sample());
    for (typed, label, to) in [
        ("归", "归档", Route::Archive),
        ("conn", "连接器", Route::Connectors),
        ("设置", "设置", Route::Settings),
    ] {
        app.window(cx, |w, cx| {
            w.press(captain_desktop::app::shell::KEYS[1], cx);
        });
        app.window(cx, |w, cx| w.input(typed, cx));
        app.window(cx, |w, _| {
            assert_eq!(w.find("palette-hit-0").label(), Some(label));
        });
        app.window(cx, |w, cx| w.press("enter", cx));
        assert_eq!(app.route(cx), to);
        support::wait(cx, 500);
    }
}

fn many(n: usize) -> captain_desktop::store::model::Data {
    let mut data = support::sample();
    data.nodes.extend(
        (0..n).map(|i| support::node(&format!("m_{i}"), None, &format!("杂事 {i}"), "todo")),
    );
    data
}

/// With long names above it, a task's own name had no room left in the search box.
#[gpui_kit::test]
fn search_box_shows_the_name_of_a_task_under_long_ones(cx: &mut TestAppContext) {
    let mut data = support::sample();
    data.nodes[0].title =
        "把订单服务从单体里拆出来，数据库也分开，旧接口保留三个月再下线".repeat(2);
    let app = support::open(cx, data);
    app.window(cx, |w, cx| {
        w.press(captain_desktop::app::shell::KEYS[1], cx);
    });
    app.window(cx, |w, cx| w.input("加重", cx));
    app.window(cx, |w, _| {
        let name = w.find("palette-title-0").bounds();
        let row = w.find("palette-hit-0").bounds();
        assert!(name.size.width > gpui_kit::px(20.), "{name:?}");
        assert!(name.right() < row.right(), "{name:?} {row:?}");
    });
}

#[gpui_kit::test]
fn search_box_says_when_there_are_more_and_drops_a_task_that_is_gone(cx: &mut TestAppContext) {
    let app = support::open(cx, many(14));
    app.window(cx, |w, cx| {
        w.press(captain_desktop::app::shell::KEYS[1], cx);
    });
    app.window(cx, |w, _| {
        assert!(w.try_find("palette-hit-12").is_none());
        let more = w.find("palette-more").label().map(str::to_owned);
        assert!(more.is_some_and(|m| m.contains("还有 3 个")));
    });
    // The choice is on 杂事 1; 杂事 0, above it, goes: the choice stays.
    app.window(cx, |w, cx| {
        w.press("down", cx);
        w.press("down", cx);
    });
    let mut data = many(14);
    data.nodes.retain(|n| n.id != "m_0");
    app.set_data(cx, data);
    app.window(cx, |w, cx| w.press("enter", cx));
    assert_eq!(app.route(cx), Route::task("m_1"));
}

/// A link from a library page, say, to a task archived since.
#[gpui_kit::test]
fn a_task_that_is_gone_says_so(cx: &mut TestAppContext) {
    let app = support::open(cx, support::sample());
    app.go(cx, Route::task("t_long_gone"));
    app.window(cx, |w, _| {
        assert!(w.try_find("term-empty").is_none());
        assert!(w.try_find("term-gone").is_some());
    });
    app.window(cx, |w, cx| w.click("term-gone-archive", cx));
    assert_eq!(app.route(cx), Route::Archive);
}

/// The keyboard went to the first button of the window: what was typed was lost, and Enter left the
/// page.
#[gpui_kit::test]
fn closing_the_search_box_gives_the_keyboard_back(cx: &mut TestAppContext) {
    let app = support::open(cx, support::sample());
    app.window(cx, |w, cx| w.input("前半句", cx));
    app.window(cx, |w, cx| {
        w.press(captain_desktop::app::shell::KEYS[1], cx);
    });
    app.window(cx, |w, _| assert!(w.try_find("palette-hit-0").is_some()));
    app.window(cx, |w, cx| w.press("escape", cx));
    support::wait(cx, 500);
    app.window(cx, |w, cx| w.input("后半句", cx));
    app.window(cx, |w, cx| w.press("enter", cx));
    let calls = app.calls(cx);
    let sent = calls.iter().find(|c| c.method == "captain.send");
    assert_eq!(sent.expect("sent").params["text"], "前半句后半句");
}

#[gpui_kit::test]
fn the_sidebar_edge_drags_to_resize_within_bounds(cx: &mut TestAppContext) {
    let app = support::open(cx, support::sample());
    let width = |app: &support::TestApp, cx: &mut TestAppContext| {
        app.window(cx, |w, _| f32::from(w.find("sidebar").bounds().size.width))
    };
    assert!((width(&app, cx) - 264.).abs() < 1.);
    let edge = app.window(cx, |w, _| w.find("sidebar-edge").bounds().center());
    app.window(cx, |w, cx| {
        w.drag(edge, gpui_kit::point(px(340.), edge.y), cx);
    });
    assert!((width(&app, cx) - 340.).abs() < 2., "{}", width(&app, cx));
    // Far past the limit: held at the most the page can spare.
    let edge = app.window(cx, |w, _| w.find("sidebar-edge").bounds().center());
    app.window(cx, |w, cx| {
        w.drag(edge, gpui_kit::point(px(1200.), edge.y), cx);
    });
    assert!((width(&app, cx) - 520.).abs() < 1., "{}", width(&app, cx));
    // Let go on the title bar: the edge stayed with the pointer (exploratory test 12/23).
    let edge = app.window(cx, |w, _| w.find("sidebar-edge").bounds().center());
    let to = |x: f32, y: f32| gpui_kit::point(px(x), px(y));
    app.window(cx, |w, cx| {
        w.pointer_down(edge, MouseButton::Left, cx);
        w.pointer_move(to(300., 400.), Some(MouseButton::Left), cx);
        w.pointer_up(to(300., 5.), MouseButton::Left, cx);
        w.pointer_move(to(450., 400.), None, cx);
    });
    app.window(cx, |w, cx| w.pointer_move(to(400., 400.), None, cx));
    assert!((width(&app, cx) - 300.).abs() < 2., "{}", width(&app, cx));
}

/// Switching the language builds every page again, and half-written text went with the old ones
/// (12/22). What was sent or cancelled does not come back.
#[gpui_kit::test]
fn unsent_words_survive_the_pages_being_built_again(cx: &mut TestAppContext) {
    let home = tempfile::tempdir().unwrap();
    cx.update(|cx| captain_desktop::ui::draft::install(home.path(), cx));
    let app = support::open(cx, support::sample());
    let again = |cx: &mut TestAppContext| {
        cx.update(|cx| cx.set_global(captain_desktop::ui::language::Switched));
        cx.run_until_parked();
    };
    let write = |cx: &mut TestAppContext, id: &'static str, text: &str| {
        app.window(cx, |w, cx| w.click(id, cx));
        app.window(cx, |w, cx| w.input(text, cx));
    };
    app.go(cx, Route::NewTask);
    write(cx, "new-task-description", "清理旧分支");
    app.go(cx, Route::NeedsYou);
    write(cx, "ask-a_1-1", "别动生产库");
    again(cx);
    // The button opens the box with the words still in it.
    let answer = |cx: &mut TestAppContext| {
        app.window(cx, |w, cx| w.click("ask-a_1-1", cx));
        app.window(cx, |w, cx| w.press("enter", cx));
        support::wait(cx, 3100);
        let last = app.calls(cx).pop().expect("sent");
        // The daemon never closes this ask, so its card comes back.
        support::wait(cx, 5100);
        last.params["message"].as_str().unwrap_or("").to_owned()
    };
    assert_eq!(answer(cx), "别动生产库");
    again(cx);
    assert_eq!(answer(cx), "", "sent words do not come back");
    write(cx, "ask-a_1-1", "算了");
    app.window(cx, |w, cx| w.click("ask-a_1-cancel", cx));
    again(cx);
    assert_eq!(answer(cx), "", "nor cancelled ones");
    app.go(cx, Route::NewTask);
    app.window(cx, |w, cx| w.press("secondary-enter", cx));
    let sent = app.calls(cx);
    assert!(
        sent.iter()
            .any(|c| c.params.to_string().contains("清理旧分支")),
        "{sent:?}"
    );
    again(cx);
    app.go(cx, Route::NewTask);
    app.window(cx, |w, _| {
        assert_eq!(w.find("new-task-description").value().unwrap_or(""), "");
    });
}

/// Each app wrote its whole list, so the last one to write dropped the other's words.
#[gpui_kit::test]
fn two_apps_on_one_home_keep_each_other_s_words(cx: &mut TestAppContext) {
    use captain_desktop::ui::{draft, kept};
    let home = tempfile::tempdir().unwrap();
    let file = home.path().join("desktop-unsent.json");
    cx.update(|cx| {
        draft::install(home.path(), cx);
        kept::put("mine", "一".to_owned(), cx);
        std::fs::write(&file, r#"[["mine","一"],["theirs","二"]]"#).unwrap();
        kept::put("mine", "一二".to_owned(), cx);
        kept::put("also mine", "三".to_owned(), cx);
        kept::forget("also mine", cx);
        draft::install(home.path(), cx);
        assert_eq!(kept::get("mine", cx), Some("一二".to_owned()));
        assert_eq!(kept::get("theirs", cx), Some("二".to_owned()));
        assert!(!kept::has("also mine", cx));
    });
}

#[gpui_kit::test]
fn a_long_title_leaves_the_bars_buttons_in_a_narrow_window(cx: &mut TestAppContext) {
    let mut d = support::sample();
    for n in &mut d.nodes {
        n.title = "把优惠券规则搬进新的模块".repeat(5);
    }
    let app = support::open_wide(cx, d, 700.);
    app.go(
        cx,
        Route::Task {
            id: "t_a".into(),
            tab: TaskTab::Work,
        },
    );
    app.window(cx, |w, _| {
        for id in ["needs-you", "task-tree"] {
            let at = w.find(id).bounds();
            assert!(f32::from(at.right()) <= 700., "{id}: {at:?}");
        }
        // The path still names the task, and is all there for a screen reader.
        let crumb = w.find("crumb-2");
        assert!(f32::from(crumb.bounds().size.width) > 40.);
        assert!(crumb.label().is_some_and(|l| l.chars().count() == 60));
    });
}

/// The bar zooms the window on a double click, which the test window refuses with a panic.
#[gpui_kit::test]
fn a_double_click_on_a_button_of_the_bar_does_not_zoom_the_window(cx: &mut TestAppContext) {
    let app = support::open(cx, support::sample());
    app.go(cx, Route::task("t_a"));
    app.window(cx, |w, cx| w.double_click("home", cx));
    assert_eq!(app.route(cx), Route::Home);
    app.window(cx, |w, cx| w.double_click("report-problem", cx));
    app.window(cx, |w, cx| w.double_click("needs-you", cx));
}

/// At a larger text size the title bar holds its buttons: they hung out below it.
#[gpui_kit::test]
fn the_title_bar_grows_with_the_text(cx: &mut TestAppContext) {
    let app = support::open(cx, support::sample());
    for rem in [13., 16., 22.] {
        cx.update(|cx| Theme::update(cx, |t| t.font_size = px(rem)));
        cx.run_until_parked();
        app.window(cx, |w, _| {
            let (button, below) = (w.find("needs-you").bounds(), w.find("sidebar").bounds());
            assert!(button.top() >= px(0.), "{rem}: {button:?}");
            assert!(
                button.bottom() <= below.top(),
                "{rem}: {button:?} {below:?}"
            );
        });
    }
}

/// ⌘W did nothing, in the frame, in a dialog or with the keyboard in a box; there was no menu for it.
#[gpui_kit::test]
fn the_window_closes_by_its_key(cx: &mut TestAppContext) {
    use captain_desktop::app::window_keys::KEYS;
    let app = support::open(cx, support::sample());
    let menus = cx.update(|cx| cx.get_menus()).unwrap_or_default();
    {
        assert_eq!(menus.last().unwrap().name.as_ref(), "窗口");
    }
    app.window(cx, |w, cx| {
        w.click("captain-input", cx);
        w.input("写到一半", cx);
    });
    app.window(cx, |w, cx| w.press(KEYS[0], cx));
    cx.run_until_parked();
    assert_eq!(cx.update(|cx| cx.windows().len()), 0);
}
