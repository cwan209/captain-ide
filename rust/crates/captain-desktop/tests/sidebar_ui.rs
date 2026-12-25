//! Headless tests of the sidebar (line H) in the real frame on a fake store.
#![cfg(any(target_os = "macos", captain_desktop_linux))]
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod support;

use captain_desktop::app::routes::{Route, TaskTab};
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{
    AppContext as _, PlatformInput, ScrollDelta, ScrollEvent, TestAppContext, point, px,
};

/// One frame of a 60 Hz screen.
fn frame(app: &support::TestApp, cx: &mut TestAppContext) {
    cx.executor()
        .advance_clock(std::time::Duration::from_micros(16_667));
    cx.update_window(app.handle.into(), |_, window, cx| {
        window.simulate_next_frame(cx);
    })
    .expect("window open");
    cx.run_until_parked();
}

/// Lets what moves come to rest.
fn settle(app: &support::TestApp, cx: &mut TestAppContext) {
    app.window(cx, |_, _| ());
    for _ in 0..90 {
        frame(app, cx);
    }
}

/// Top and height of `id` on screen.
fn place(app: &support::TestApp, cx: &mut TestAppContext, id: &'static str) -> (f32, f32) {
    app.window(cx, |w, _| {
        let b = w.find(id).bounds();
        (f32::from(b.origin.y), f32::from(b.size.height))
    })
}

#[gpui_kit::test]
fn the_pill_slides_to_the_chosen_row_and_stays_on_it(cx: &mut TestAppContext) {
    let mut data = support::sample();
    data.nodes
        .push(support::node("t_a1", Some("t_a"), "改重试次数", "todo"));
    let app = support::open(cx, data);
    let home = place(&app, cx, "sidebar-home");
    assert_eq!(place(&app, cx, "sidebar-pill"), home);
    app.go(cx, Route::task("t_b"));
    // On its way: neither here nor there.
    app.window(cx, |_, _| ());
    for _ in 0..4 {
        frame(&app, cx);
    }
    let (y, _) = place(&app, cx, "sidebar-pill");
    let (to, _) = place(&app, cx, "task-t_b");
    assert!(home.0 + 5. < y && y < to - 1., "{} {y} {to}", home.0);
    settle(&app, cx);
    let row = place(&app, cx, "task-t_b");
    assert_eq!(place(&app, cx, "sidebar-pill"), row);
    // A tree opening above moves the row down, and the pill with it at every step.
    app.window(cx, |w, cx| w.click("fold-t_a", cx));
    for _ in 0..90 {
        frame(&app, cx);
        let row = place(&app, cx, "task-t_b");
        assert_eq!(place(&app, cx, "sidebar-pill"), row);
    }
    assert!(place(&app, cx, "task-t_b").0 > row.0 + 20.);
    // The chosen row folded away: the pill goes to the task it is folded into.
    app.window(cx, |w, cx| w.click("fold-t_root", cx));
    settle(&app, cx);
    let root = place(&app, cx, "task-t_root");
    assert_eq!(place(&app, cx, "sidebar-pill"), root);
    app.go(cx, Route::Archive);
    app.window(cx, |w, _| assert!(w.try_find("sidebar-pill").is_none()));
}

#[gpui_kit::test]
fn a_folded_tree_says_that_something_in_it_waits(cx: &mut TestAppContext) {
    let app = support::open(cx, support::sample());
    app.window(cx, |w, cx| w.click("fold-t_root", cx));
    settle(&app, cx);
    app.window(cx, |w, _| {
        assert!(w.try_find("task-t_a").is_none());
        let label = w.find("task-t_root").label().map(str::to_owned);
        assert_eq!(label.as_deref(), Some("重写登录流程 · 等你处理"));
    });
}

#[gpui_kit::test]
fn a_long_main_title_takes_two_lines_and_pointing_at_it_moves_nothing(cx: &mut TestAppContext) {
    let mut data = support::sample();
    let mut long = support::node("t_long", None, &"把优惠券规则搬过去".repeat(5), "todo");
    long.badges.cost_usd = 1.5;
    data.nodes.push(long);
    let short = support::node("t_short", None, "整理文档", "todo");
    data.nodes.push(short);
    let app = support::open(cx, data);
    let (_, one) = place(&app, cx, "task-t_short");
    let long = place(&app, cx, "task-t_long");
    assert!((long.1 - one - 22.).abs() < 0.5, "{one} {}", long.1);
    app.window(cx, |w, cx| w.hover("task-t_long", cx));
    settle(&app, cx);
    assert_eq!(place(&app, cx, "task-t_long"), long);
}

#[gpui_kit::test]
fn tasks_open_their_page_and_the_current_tree_unfolds(cx: &mut TestAppContext) {
    let mut data = support::sample();
    data.nodes
        .push(support::node("t_other", None, "整理文档", "todo"));
    data.nodes
        .push(support::node("t_o1", Some("t_other"), "改 README", "todo"));
    let app = support::open(cx, data);
    app.window(cx, |w, _| {
        // The title bar has it on every page.
        assert!(w.try_find("sidebar-needs-you").is_none());
        // The first main task is current before any pick: its subtasks show, the other's don't.
        assert_eq!(w.find("task-t_a").label(), Some("加重试 · 等你处理"));
        assert_eq!(w.find("task-state-t_a").label(), Some("等你处理"));
        assert!(w.try_find("task-t_b").is_some());
        assert!(w.try_find("task-t_o1").is_none());
    });
    // Opening the other main task folds the first back up and unfolds the other.
    let tree = Route::Task {
        id: "t_other".into(),
        tab: TaskTab::Plan,
    };
    app.window(cx, |w, cx| w.click("task-t_other", cx));
    assert_eq!(app.route(cx), tree);
    settle(&app, cx);
    app.window(cx, |w, _| {
        assert!(w.try_find("task-t_a").is_none());
        assert!(w.try_find("task-t_o1").is_some());
    });
    // The triangle folds without leaving the page.
    app.window(cx, |w, cx| w.click("fold-t_other", cx));
    assert_eq!(app.route(cx), tree);
    settle(&app, cx);
    app.window(cx, |w, _| assert!(w.try_find("task-t_o1").is_none()));
    // A page reached from elsewhere unfolds its tree here too.
    app.go(cx, Route::task("t_b"));
    settle(&app, cx);
    app.window(cx, |w, _| assert!(w.try_find("task-t_a").is_some()));
}

#[gpui_kit::test]
fn entries_go_to_their_pages(cx: &mut TestAppContext) {
    let app = support::open(cx, support::sample());
    for (id, to) in [
        ("sidebar-new", Route::NewTask),
        ("sidebar-library", Route::Wiki { slug: None }),
        ("sidebar-connectors", Route::Connectors),
        ("sidebar-archive", Route::Archive),
        ("sidebar-settings", Route::Settings),
        ("sidebar-home", Route::Home),
    ] {
        app.window(cx, |w, cx| w.click(id, cx));
        assert_eq!(app.route(cx), to, "{id}");
    }
}

#[gpui_kit::test]
fn a_task_right_click_runs_the_shared_task_menu(cx: &mut TestAppContext) {
    let app = support::open(cx, support::sample());
    app.window(cx, |w, cx| w.right_click("task-t_b", cx));
    app.window(cx, |w, cx| support::click_label(w, "启动运行", cx));
    let calls = app.calls(cx);
    assert_eq!(
        calls.last().map(|c| (c.method.clone(), c.params.clone())),
        Some(("run.start".to_owned(), serde_json::json!({"taskId": "t_b"})))
    );
    app.window(cx, |w, _| {
        assert_eq!(w.find("sidebar-notice").label(), Some("已启动「写测试」"));
    });
    // It goes after a while: it is not the task's state.
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(7));
    cx.run_until_parked();
    app.window(cx, |w, _| assert!(w.try_find("sidebar-notice").is_none()));
    // The browser opens from here; it used to only go to the task page.
    app.window(cx, |w, cx| w.right_click("task-t_b", cx));
    app.window(cx, |w, cx| support::click_label(w, "打开浏览器", cx));
    assert_eq!(app.route(cx), Route::Home);
    support::assert_browser_opened(&app, "sidebar-notice", "t_b", cx);
    // The form opens right here (#670), not only the task's page.
    app.window(cx, |w, cx| w.right_click("task-t_b", cx));
    app.window(cx, |w, cx| {
        support::click_label(w, "编辑标题、说明、完成条件、模型…", cx);
    });
    app.window(cx, |w, _| assert!(w.try_find("form-ok").is_some()));
}

#[gpui_kit::test]
fn rows_say_how_they_stand_and_what_they_cost_under_the_pointer(cx: &mut TestAppContext) {
    let mut data = support::sample();
    for n in &mut data.nodes {
        if n.id == "t_root" {
            n.badges.total = 2;
            n.badges.cost_usd = 1.5;
        }
        if n.id == "t_b" {
            n.display_state = "blocked".into();
        }
    }
    data.deps.push(captain_desktop::store::model::Dep {
        blocker_id: "t_a".into(),
        blocked_id: "t_b".into(),
        ..Default::default()
    });
    let app = support::open(cx, data);
    app.window(cx, |w, _| {
        // The cost waits for the pointer: it took the title's room (240 px sidebar).
        let under = w.find("task-standing-t_root");
        assert_eq!(under.label(), Some("等你处理 · 0/2"));
        // Close under it: the mark beside both lines once pushed the words out of the row.
        let gap = under.bounds().origin.y - w.find("title-t_root").bounds().bottom();
        assert!(gap.abs() < gpui_kit::px(1.), "{gap:?}");
        let waits = w.find("task-standing-t_b").label().map(str::to_owned);
        assert_eq!(waits.as_deref(), Some("等「加重试」"));
        assert!(w.try_find("task-state-t_b").is_none());
        assert!(w.try_find("task-cost-t_root").is_none());
    });
    app.window(cx, |w, cx| w.hover("task-t_root", cx));
    app.window(cx, |w, _| {
        assert_eq!(w.find("task-cost-t_root").label(), Some("$1.50"));
    });
}

/// Pointing at a row cut its name to 「订单服务失…」 to make room for the cost (walk-through 12/23): a
/// name that needs the room keeps it, on one line or two.
#[gpui_kit::test]
fn pointing_at_a_row_never_takes_letters_from_its_name(cx: &mut TestAppContext) {
    let app = support::open(cx, support::sample());
    let mut lines = Vec::new();
    for letters in 4..40 {
        let mut data = support::sample();
        for n in &mut data.nodes {
            if n.id == "t_root" {
                n.title = "m".repeat(letters);
                n.badges.cost_usd = 1.5;
            }
        }
        app.set_data(cx, data);
        app.window(cx, |w, cx| w.hover("sidebar-home", cx));
        let before = app.window(cx, |w, _| w.find("title-t_root").bounds());
        app.window(cx, |w, cx| w.hover("task-t_root", cx));
        app.window(cx, |w, _| {
            let cost = w.try_find("task-cost-t_root").is_some();
            assert_eq!(cost, w.find("title-t_root").bounds() != before);
            lines.push((cost, before.size.height > gpui_kit::px(30.)));
        });
    }
    lines.dedup();
    // Room for the cost, then only for the name, then a second line.
    assert_eq!(lines, [(true, false), (false, false), (false, true)]);
}

/// The name's tooltip lay over the right-click menu's first entries (Mac mini 12/22).
#[gpui_kit::test]
fn a_right_click_takes_the_name_away_from_the_menu(cx: &mut TestAppContext) {
    use gpui_kit::{MouseButton, MouseDownEvent, MouseMoveEvent, PlatformInput};
    let app = support::open(cx, support::sample());
    let settle = |cx: &mut TestAppContext| {
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(1));
        cx.run_until_parked();
    };
    app.window(cx, |w, cx| w.hover("title-t_root", cx));
    settle(cx);
    app.window(cx, |w, _| assert!(w.try_find("whole-text").is_some()));
    app.window(cx, |w, cx| {
        let position = w.mouse_position();
        w.dispatch_event(
            PlatformInput::MouseDown(MouseDownEvent {
                button: MouseButton::Right,
                position,
                click_count: 1,
                ..Default::default()
            }),
            cx,
        );
        // The hand shakes before the menu is drawn: this started the tooltip again.
        w.dispatch_event(
            PlatformInput::MouseMove(MouseMoveEvent {
                position: position + gpui_kit::point(gpui_kit::px(1.), gpui_kit::px(0.)),
                ..Default::default()
            }),
            cx,
        );
    });
    settle(cx);
    app.window(cx, |w, _| assert!(w.try_find("whole-text").is_none()));
}

#[gpui_kit::test]
fn a_delete_that_would_lose_work_asks_first(cx: &mut TestAppContext) {
    use captain_protocol::{CaptainError, ErrorCode};
    use serde_json::json;
    let app = support::open(cx, support::sample());
    cx.update(|cx| {
        app.store.update(cx, |s, _| {
            s.answer_with(|m, p| {
                if m != "task.delete" || p["force"] == true {
                    return Ok(json!({}));
                }
                Err(CaptainError::new(
                    ErrorCode::Forbidden,
                    "1 worktree(s) have uncommitted changes: /h/.captain/worktrees/t_b",
                )
                .with_hint("pass --force")
                .with_data(json!({"dirtyWorktrees": [
                    {"taskId": "t_b", "path": "/h/.captain/worktrees/t_b", "files": ["notes.md"]}
                ]})))
            });
        });
    });
    let delete = |cx: &mut TestAppContext| {
        app.window(cx, |w, cx| w.right_click("task-t_b", cx));
        app.window(cx, |w, cx| support::click_label(w, "删除…", cx));
        app.window(cx, |w, cx| support::click_label(w, "彻底删除", cx));
    };
    let forced = |cx: &mut TestAppContext| {
        app.calls(cx)
            .iter()
            .filter(|c| c.method == "task.delete" && c.params["force"] == true)
            .count()
    };
    delete(cx);
    app.window(cx, |w, cx| {
        assert_eq!(
            w.find("leftovers-t_b").label(),
            Some("写测试: notes.md"),
            "the task and its files, no path"
        );
        assert!(w.try_find("sidebar-notice").is_none());
        w.click("leftovers-look", cx);
    });
    assert_eq!(
        app.route(cx),
        Route::Task {
            id: "t_b".into(),
            tab: TaskTab::Code
        }
    );
    assert_eq!(forced(cx), 0);
    delete(cx);
    app.window(cx, |w, cx| w.click("leftovers-discard", cx));
    assert_eq!(forced(cx), 1);
    app.window(cx, |w, _| {
        assert_eq!(
            w.find("sidebar-notice").label(),
            Some("已彻底删除「写测试」")
        );
    });
}

/// Exploratory V7: the changes of a deleted subtask shipped, and nothing said so.
#[gpui_kit::test]
fn a_delete_that_leaves_changes_behind_says_how_to_take_them_out(cx: &mut TestAppContext) {
    use serde_json::json;
    let undo = "git -C /h/.captain/worktrees/t_a revert --no-edit -m 1 0a1b2c3d4e5f";
    let app = support::open(cx, support::sample());
    cx.update(|cx| {
        app.store.update(cx, |s, _| {
            s.answer_with(move |m, _| {
                Ok(if m == "task.delete" {
                    json!({"stillShips": {
                        "taskId": "t_a", "title": "登录", "branch": "captain/t_a", "undo": undo
                    }})
                } else {
                    json!({})
                })
            });
        });
    });
    app.window(cx, |w, cx| w.right_click("task-t_b", cx));
    app.window(cx, |w, cx| support::click_label(w, "删除…", cx));
    app.window(cx, |w, cx| support::click_label(w, "彻底删除", cx));
    app.window(cx, |w, _| {
        assert_eq!(w.find("ships-undo").label(), Some(undo));
        assert_eq!(
            w.find("sidebar-notice").label(),
            Some("已彻底删除「写测试」")
        );
    });
    // The ring starts on 复制命令, where Enter closed the dialog and copied nothing.
    app.window(cx, |w, cx| w.press("enter", cx));
    app.window(cx, |w, _| assert!(w.try_find("ships-undo").is_none()));
    let copied = cx.read_from_clipboard().and_then(|c| c.text());
    assert_eq!(copied.as_deref(), Some(undo));
}

#[gpui_kit::test]
fn a_failure_can_be_closed_and_goes_with_its_task(cx: &mut TestAppContext) {
    use captain_protocol::{CaptainError, ErrorCode};
    let app = support::open(cx, support::sample());
    cx.update(|cx| {
        app.store.update(cx, |s, _| {
            s.answer_with(|_, _| Err(CaptainError::new(ErrorCode::Conflict, "busy")));
        });
    });
    let fail = |cx: &mut TestAppContext| {
        app.window(cx, |w, cx| w.right_click("task-t_b", cx));
        app.window(cx, |w, cx| support::click_label(w, "启动运行", cx));
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(60));
        cx.run_until_parked();
        app.window(cx, |w, _| assert!(w.try_find("sidebar-notice").is_some()));
    };
    fail(cx);
    app.window(cx, |w, cx| w.click("sidebar-notice-close", cx));
    app.window(cx, |w, _| assert!(w.try_find("sidebar-notice").is_none()));
    fail(cx);
    // Archived or deleted, from here or anywhere else.
    let mut data = support::sample();
    data.nodes.retain(|n| n.id != "t_b");
    app.set_data(cx, data);
    app.window(cx, |w, _| assert!(w.try_find("sidebar-notice").is_none()));
}

/// The rows are placed by hand, so they stayed at the normal size when everything else grew.
#[gpui_kit::test]
fn the_rows_follow_the_text_size(cx: &mut TestAppContext) {
    use captain_desktop::ui::text_size;
    let app = support::open(cx, support::sample());
    app.go(cx, Route::task("t_b"));
    settle(&app, cx);
    let ids = ["sidebar-home", "task-t_root", "task-t_a", "task-t_b"];
    let before = ids.map(|id| place(&app, cx, id));
    let top = before[0].0;
    cx.update(|cx| text_size::set(140, cx));
    settle(&app, cx);
    // The title bar and the edge around the list grow too.
    let moved = place(&app, cx, ids[0]).0;
    for (id, (y, height)) in ids.into_iter().zip(before) {
        let (now, tall) = place(&app, cx, id);
        assert!((tall - height * 1.4).abs() < 1., "{id}: {height} {tall}");
        let off = now - moved - (y - top) * 1.4;
        assert!(off.abs() < 1., "{id}: {off}");
    }
    let (y, height) = place(&app, cx, "task-t_b");
    let (pill, tall) = place(&app, cx, "sidebar-pill");
    // They are placed from different edges, each rounded to the screen's pixels.
    assert!(
        (pill - y).abs() < 1. && (tall - height).abs() < 1.,
        "{y} {pill}"
    );
}

/// Scrolled down a long list, Home and + 新任务 were out of reach.
#[gpui_kit::test]
fn home_and_new_task_stay_while_the_tasks_scroll(cx: &mut TestAppContext) {
    let mut data = support::sample();
    for i in 0..60 {
        let id = format!("t_{i}");
        data.nodes
            .push(support::node(&id, None, "一个任务", "todo"));
    }
    let app = support::open(cx, data);
    app.go(cx, Route::task("t_1"));
    settle(&app, cx);
    let fixed = ["sidebar-home", "sidebar-new"].map(|id| place(&app, cx, id));
    let row = place(&app, cx, "task-t_1");
    let new = fixed[1].0 + fixed[1].1;
    // First until the row is half behind the heading, then far past it.
    for (by, shown) in [(row.0 - new, true), (900., false)] {
        app.window(cx, |w, cx| {
            let at = w.find("sidebar").bounds().center();
            w.dispatch_event(
                PlatformInput::Scroll(ScrollEvent {
                    position: at,
                    delta: ScrollDelta::Pixels(point(px(0.), px(-by - 8.))),
                    ..Default::default()
                }),
                cx,
            );
        });
        settle(&app, cx);
        for (id, was) in ["sidebar-home", "sidebar-new"].into_iter().zip(fixed) {
            assert_eq!(place(&app, cx, id), was);
        }
        let (y, height) = place(&app, cx, "sidebar-pill");
        assert!(y >= new, "the pill is over the heading: {y} {new}");
        assert_eq!(height > 0., shown, "{height}");
    }
}

#[gpui_kit::test]
fn a_tree_that_just_finished_keeps_its_title_and_unfolds_when_it_grows(cx: &mut TestAppContext) {
    let mut data = support::sample();
    let mut tree = support::node("t_big", None, "整理文档和示例", "running");
    tree.badges.total = 1;
    tree.badges.cost_usd = 12.5;
    data.nodes.push(tree);
    let part = support::node("t_big1", Some("t_big"), "写说明", "running");
    data.nodes.push(part);
    let app = support::open(cx, data.clone());
    let set = |data: &mut captain_desktop::store::model::Data, state: &str| {
        for n in data.nodes.iter_mut().filter(|n| n.id.starts_with("t_big")) {
            n.display_state = state.into();
        }
    };
    set(&mut data, "done");
    app.set_data(cx, data.clone());
    app.window(cx, |w, cx| w.hover("task-t_big", cx));
    app.window(cx, |w, _| {
        assert_eq!(w.find("task-standing-t_big").label(), Some("刚完成"));
        assert!(w.try_find("task-t_big1").is_none());
    });
    set(&mut data, "running");
    let more = support::node("t_big2", Some("t_big"), "再补一段", "todo");
    data.nodes.push(more);
    app.set_data(cx, data);
    settle(&app, cx);
    app.window(cx, |w, _| {
        assert!(w.try_find("task-t_big2").is_some());
        let now = w.find("task-standing-t_big").label().map(str::to_owned);
        assert_eq!(now.as_deref(), Some("进行中 · 0/2"));
        assert!(w.try_find("task-t_a").is_none(), "one tree is open");
    });
}

/// It got the room of two lines and was still cut to one, with a gap under it.
#[gpui_kit::test]
fn a_long_title_without_subtasks_uses_both_its_lines(cx: &mut TestAppContext) {
    let mut data = support::sample();
    let title = "把优惠券规则搬过去".repeat(5);
    data.nodes
        .push(support::node("t_long", None, &title, "todo"));
    let app = support::open(cx, data);
    let (_, height) = place(&app, cx, "title-t_long");
    assert!((height - 44.).abs() < 0.5, "{height}");
}

/// Luke 12/24: the tick is enough for what is done, so its row is only its title.
#[gpui_kit::test]
fn a_finished_task_has_no_words(cx: &mut TestAppContext) {
    let mut data = support::sample();
    let old = support::node("t_old", None, "删旧开关", "done");
    data.nodes.push(old);
    let next = support::node("t_next", None, "升级 Node", "todo");
    data.nodes.push(next);
    let app = support::open(cx, data);
    let (_, done) = place(&app, cx, "task-t_old");
    let (_, todo) = place(&app, cx, "task-t_next");
    assert!((todo - done - 18.).abs() < 0.5, "{done} {todo}");
    app.window(cx, |w, _| {
        assert!(w.try_find("task-standing-t_old").is_none());
        let words = w.find("task-standing-t_next").label().map(str::to_owned);
        assert_eq!(words.as_deref(), Some("还没开始"));
    });
}

/// At large text the sidebar has room for one of the two: the name comes first.
#[gpui_kit::test]
fn a_word_never_takes_a_subtasks_name(cx: &mut TestAppContext) {
    let mut data = support::sample();
    let long = support::node("t_long", Some("t_root"), "把优惠券规则搬过去", "todo");
    data.nodes.push(long);
    let app = support::open(cx, data);
    app.window(cx, |w, _| {
        assert!(w.try_find("task-state-t_long").is_some());
    });
    cx.update(|cx| captain_desktop::ui::text_size::set(140, cx));
    settle(&app, cx);
    let word = app.window(cx, |w, _| w.try_find("task-state-t_long").is_some());
    let name = app.window(cx, |w, _| w.find("title-t_long").bounds().size.width);
    assert!(!word, "{name:?}");
}
