//! What moves on screen must not redraw the window (`ui::motion`): with a task running, a redraw
//! per frame made Home cost more CPU the longer Captain's chat was (12/22: 5 % of a core with 1
//! message, 24 % with 100). Counted in redraws, not time, so a busy machine changes nothing.
#![cfg(any(target_os = "macos", captain_desktop_linux))]
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod support;

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use captain_desktop::app::frame::Frame;
use captain_desktop::app::nav;
use captain_desktop::app::routes::{Route, TaskTab};
use captain_desktop::store::Store;
use captain_desktop::store::model::{Data, Node, Run};
use gpui_kit::base::Root;
use gpui_kit::prelude::*;
use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{Context, Entity, TestAppContext, Window, WindowHandle, px, size};
use serde_json::{Value, json};

/// The app's frame, counting how often the window is drawn: a drawn window renders its root.
struct Watched {
    frame: Entity<Frame>,
    drawn: Rc<Cell<usize>>,
}

impl Render for Watched {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.drawn.set(self.drawn.get() + 1);
        self.frame.clone()
    }
}

struct Counted {
    window: WindowHandle<Root>,
    drawn: Rc<Cell<usize>>,
}

fn open(cx: &mut TestAppContext, data: Data, messages: usize) -> Counted {
    open_with(cx, data, messages, |_| json!({}))
}

/// `answer`: what the daemon says to everything but Captain's history.
fn open_with(
    cx: &mut TestAppContext,
    data: Data,
    messages: usize,
    answer: fn(&str) -> Value,
) -> Counted {
    cx.update(gpui_kit::init);
    let items: Vec<Value> = (0..messages)
        .map(|i| {
            let kind = ["user_text", "assistant_text"][i % 2];
            json!({"id": format!("m_{i}"), "runId": "r_1", "turnId": format!("t_{}", i / 2),
                "origin": "user", "kind": kind, "createdAt": "2026-12-20T00:00:00Z",
                "body": format!("{i}. {}", "把优惠券规则搬到新模块，旧名字留着。".repeat(18))})
        })
        .collect();
    let page = json!({"nextCursor": null, "items": items});
    cx.update(|cx| {
        nav::install(
            |_| {
                let mut store = Store::fake(data);
                store.answer_with(move |method, _| {
                    Ok(if method == "captain.history" {
                        page.clone()
                    } else {
                        answer(method)
                    })
                });
                store
            },
            cx,
        );
        captain_desktop::app::shell::install(cx);
    });
    let drawn = Rc::new(Cell::new(0));
    let count = drawn.clone();
    let window = cx.open_window(size(px(1280.), px(820.)), |window, cx| {
        let frame = cx.new(|cx| Frame::new(window, cx));
        let watched = cx.new(|_| Watched {
            frame,
            drawn: count,
        });
        Root::new(watched, window, cx)
    });
    cx.run_until_parked();
    Counted { window, drawn }
}

impl Counted {
    /// Redraws in one second of a 60 Hz screen that nobody touches.
    fn in_a_second(&self, cx: &mut TestAppContext) -> usize {
        let before = self.drawn.get();
        for _ in 0..60 {
            cx.executor().advance_clock(Duration::from_micros(16_667));
            cx.update_window(self.window.into(), |_, window, cx| {
                window.simulate_next_frame(cx);
            })
            .expect("window open");
            cx.run_until_parked();
        }
        self.drawn.get() - before
    }

    fn shows(&self, id: &'static str, cx: &mut TestAppContext) -> bool {
        let found = cx.update_window(self.window.into(), |_, w, cx| {
            w.render_frame(cx);
            w.try_find(id).is_some()
        });
        found.expect("window open")
    }
}

/// Captain at work on an answer, or resting.
fn with_captain(status: &str) -> Data {
    let mut d = support::sample();
    // News from Captain: the panel reads its history.
    d.bumps.insert("captain".into(), 1);
    d.runs.insert(
        "r_cap".into(),
        Run {
            id: "r_cap".into(),
            role: "captain".into(),
            state: "running".into(),
            agent_status: Some(status.into()),
            ..Run::default()
        },
    );
    d
}

#[gpui_kit::test]
fn a_running_task_does_not_redraw_the_chat(cx: &mut TestAppContext) {
    let app = open(cx, with_captain("done"), 100);
    assert!(app.shows("captain-msg-99", cx));
    // The scrollbar shows for a moment after the chat opens. It looks at the real clock when to
    // go, which stands still here, so it asks again every two seconds.
    app.in_a_second(cx);
    let n = app.in_a_second(cx);
    assert!(n <= 1, "{n} redraws in a second");
}

#[gpui_kit::test]
fn what_agents_do_moves_in_the_sidebar_without_a_redraw(cx: &mut TestAppContext) {
    let mut d = with_captain("done");
    for (i, activity) in ["coding", "testing", "debugging", "reading"]
        .iter()
        .enumerate()
    {
        let id = format!("t_do{i}");
        d.nodes.push(Node {
            id: id.clone(),
            title: (*activity).into(),
            display_state: "running".into(),
            ..Node::default()
        });
        let run = Run {
            id: format!("r_do{i}"),
            task_id: Some(id),
            role: "worker".into(),
            state: "working".into(),
            activity: Some((*activity).into()),
            ..Run::default()
        };
        d.runs.insert(run.id.clone(), run);
    }
    let app = open(cx, d, 2);
    assert!(app.shows("doing-t_do0", cx) && app.shows("doing-t_do3", cx));
    app.in_a_second(cx);
    let n = app.in_a_second(cx);
    assert!(n <= 1, "{n} redraws in a second");
}

#[gpui_kit::test]
fn a_captain_at_work_redraws_only_for_its_clock(cx: &mut TestAppContext) {
    let app = open(cx, with_captain("working"), 100);
    assert!(app.shows("captain-thinking", cx));
    app.in_a_second(cx);
    let n = app.in_a_second(cx);
    assert!(n <= 2, "{n} redraws in a second");
}

#[gpui_kit::test]
fn no_page_redraws_for_a_running_task(cx: &mut TestAppContext) {
    let app = open(cx, with_captain("done"), 2);
    let task = |tab| Route::Task {
        id: "t_root".into(),
        tab,
    };
    let mut pages = vec![
        Route::Archive,
        Route::Artifacts,
        Route::Lessons,
        Route::Connectors,
        Route::NeedsYou,
        Route::NewTask,
        Route::Settings,
        Route::Problems,
        Route::Wiki { slug: None },
    ];
    pages.extend(TaskTab::ALL.map(task));
    let mut moving = Vec::new();
    for to in pages {
        cx.update(|cx| nav::go(to.clone(), cx));
        cx.run_until_parked();
        // What the page reads when it opens settles first.
        app.in_a_second(cx);
        let n = app.in_a_second(cx);
        // A blinking caret is two.
        if n > 2 {
            moving.push((to.key(), n));
        }
    }
    assert!(moving.is_empty(), "redraws in a second: {moving:?}");
}

/// An eval at work turns its rings and runs a clock on every card.
#[gpui_kit::test]
fn a_running_eval_redraws_only_for_its_clock(cx: &mut TestAppContext) {
    let app = open_with(cx, with_captain("done"), 100, |method| match method {
        "trial.list" => json!({"items": [{"id": "tr_1", "state": "running"}]}),
        "trial.show" => json!({"trial": "tr_1", "task": "t_b", "state": "running",
            "budgetUsd": 1.0, "spentUsd": 0.1, "verifier": "commands", "variants": [
              {"variant": 1, "model": "haiku", "run": "r_1", "outcome": "running", "turns": 4},
              {"variant": 2, "model": "sonnet", "run": "r_2", "outcome": "running"}]}),
        "run.list" => json!({"items": [{"id": "r_1", "startedAt": "2026-12-20T00:00:00Z"},
            {"id": "r_2", "startedAt": "2026-12-20T00:00:00Z"}]}),
        _ => json!({}),
    });
    let to = Route::Task {
        id: "t_b".into(),
        tab: TaskTab::Trial,
    };
    cx.update(|cx| nav::go(to, cx));
    cx.run_until_parked();
    assert!(app.shows("variant-1", cx));
    app.in_a_second(cx);
    let n = app.in_a_second(cx);
    assert!((1..=2).contains(&n), "{n} redraws in a second");
}

/// A key press redraws the window, so what a redraw makes must not grow with the task list
/// (12/22: a press took 1 s to show with 1,885 tasks).
#[gpui_kit::test]
fn the_sidebar_makes_only_the_rows_in_view(cx: &mut TestAppContext) {
    let mut d = with_captain("done");
    for i in 0..500 {
        let (id, title) = (
            format!("t_n{i}"),
            format!("任务 {i}：{}", "把优惠券规则搬过去".repeat(9)),
        );
        d.nodes.push(support::node(&id, None, &title, "todo"));
    }
    let app = open(cx, d, 2);
    assert!(app.shows("task-t_n0", cx));
    assert!(!app.shows("task-t_n499", cx));
    // A long title is cut to the row, not laid out past the sidebar's edge.
    let widths = cx.update_window(app.window.into(), |_, w, _| {
        ["task-t_n0", "sidebar"].map(|id| w.find(id).bounds().size.width)
    });
    let [row, sidebar] = widths.expect("window open");
    assert!(row < sidebar, "{row:?} in {sidebar:?}");
    // The last one is there once scrolled to, and its menu is made as it opens.
    let scrolled = cx.update_window(app.window.into(), |_, w, cx| {
        let down = gpui_kit::ScrollDelta::Pixels(gpui_kit::point(px(0.), px(-100_000.)));
        w.scroll("task-t_n0", down, cx);
    });
    scrolled.expect("window open");
    cx.run_until_parked();
    assert!(app.shows("task-t_n499", cx));
    let opened = cx.update_window(app.window.into(), |_, w, cx| {
        w.right_click("task-t_n499", cx);
    });
    opened.expect("window open");
    cx.run_until_parked();
    let found = cx.update_window(app.window.into(), |_, w, cx| {
        w.render_frame(cx);
        w.try_find_by_label("归档…").is_some()
    });
    assert!(found.expect("window open"), "no menu on the row");
}
