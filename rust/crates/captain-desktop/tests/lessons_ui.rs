//! Headless tests of the library's 经验 shelf.
#![cfg(any(target_os = "macos", captain_desktop_linux))]
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod support;

use std::sync::{Arc, Mutex};

use captain_desktop::app::routes::Route;
use captain_protocol::{CaptainError, ErrorCode};
use gpui_kit::TestAppContext;
use gpui_kit::test::TestWindowExt as _;
use serde_json::{Value, json};

type Book = Arc<Mutex<Vec<Value>>>;

fn lesson(id: &str, title: &str, state: &str) -> Value {
    json!({"id": id, "repo": "/w/osteria", "kind": "rule", "title": title, "body": "菜单也一样",
        "evidence": "价格都带 A$", "state": state, "taskId": "t_a", "taskTitle": "加重试",
        "createdAt": "2026-12-24T00:00:00Z", "updatedAt": "2026-12-24T00:00:00Z"})
}

/// The page over a daemon that keeps and drops as the real one does.
fn open(cx: &mut TestAppContext, items: Vec<Value>) -> (support::TestApp, Book) {
    let app = support::open(cx, support::sample());
    let book: Book = Arc::new(Mutex::new(items));
    let there = book.clone();
    cx.update(|cx| {
        app.store.update(cx, |s, _| {
            s.answer_with(move |method, p| {
                let mut all = there.lock().unwrap();
                if p.get("id").is_some() && !all.iter().any(|l| l["id"] == p["id"]) {
                    return Err(CaptainError::new(ErrorCode::NotFound, "no lesson matches"));
                }
                match method {
                    "lesson.keep" => {
                        let l = all.iter_mut().find(|l| l["id"] == p["id"]).unwrap();
                        l["state"] = json!("kept");
                        for k in ["title", "body"] {
                            if let Some(v) = p.get(k) {
                                l[k] = v.clone();
                            }
                        }
                    }
                    "lesson.drop" => all.retain(|l| l["id"] != p["id"]),
                    _ => {}
                }
                let removed = p.get("state") == Some(&json!("removed"));
                let shown = |l: &&Value| (l["state"] == "removed") == removed;
                let items: Vec<&Value> = all.iter().filter(shown).collect();
                Ok(json!({ "items": items }))
            });
        });
    });
    app.go(cx, Route::Lessons);
    cx.run_until_parked();
    (app, book)
}

fn click(app: &support::TestApp, id: &'static str, cx: &mut TestAppContext) {
    app.window(cx, |w, cx| w.click(id, cx));
    cx.run_until_parked();
}

fn title(app: &support::TestApp, cx: &mut TestAppContext) -> String {
    app.window(cx, |w, _| {
        let head = w.find("article-title");
        head.label().unwrap_or_default().to_owned()
    })
}

#[gpui_kit::test]
fn a_double_click_decides_one_lesson(cx: &mut TestAppContext) {
    let items = vec![
        lesson("l_1", "一", "proposed"),
        lesson("l_2", "二", "proposed"),
        lesson("l_3", "三", "kept"),
    ];
    let (app, book) = open(cx, items);
    for id in ["lesson-drop", "lesson-keep"] {
        click(&app, id, cx);
        // Now the next one is under the pointer.
        if app.window(cx, |w, _| w.try_find(id).is_some()) {
            app.window(cx, |w, cx| support::second_click(w, id, cx));
        }
        cx.run_until_parked();
    }
    let left = || -> Vec<Value> {
        let book = book.lock().unwrap();
        book.iter().map(|l| l["id"].clone()).collect()
    };
    assert_eq!(left(), ["l_2", "l_3"], "l_2 was never dropped");
    // The question on the button of a kept one is not answered by it.
    app.window(cx, |w, cx| w.double_click("lesson-drop", cx));
    cx.run_until_parked();
    assert_eq!(left(), ["l_2", "l_3"]);
}

#[gpui_kit::test]
fn one_decision_leads_to_the_next(cx: &mut TestAppContext) {
    let items = vec![
        lesson("l_1", "价格带 A$", "proposed"),
        lesson("l_2", "只用英文提交", "proposed"),
        lesson("l_3", "旧的", "kept"),
    ];
    let (app, book) = open(cx, items);
    assert_eq!(title(&app, cx), "价格带 A$");
    click(&app, "lesson-keep", cx);
    assert_eq!(title(&app, cx), "只用英文提交");
    // One nobody kept goes at once.
    click(&app, "lesson-drop", cx);
    let left: Vec<Value> = book
        .lock()
        .unwrap()
        .iter()
        .map(|l| l["id"].clone())
        .collect();
    assert_eq!(left, ["l_1", "l_3"]);
    // One that was kept asks once more.
    click(&app, "lesson-drop", cx);
    assert_eq!(book.lock().unwrap().len(), 2);
    app.window(cx, |w, _| assert!(w.try_find("lesson-keep").is_none()));
    click(&app, "lesson-drop", cx);
    assert_eq!(book.lock().unwrap().len(), 1);
    app.window(cx, |w, cx| w.click("lesson-task", cx));
    assert_eq!(app.route(cx), Route::task("t_a"));
}

#[gpui_kit::test]
fn it_is_kept_in_the_persons_words(cx: &mut TestAppContext) {
    let (app, book) = open(cx, vec![lesson("l_1", "价格带 A$", "proposed")]);
    click(&app, "lesson-edit", cx);
    app.window(cx, |w, cx| w.input("只有员工页。", cx));
    click(&app, "lesson-save", cx);
    let now = book.lock().unwrap()[0].clone();
    assert_eq!(now["state"], "kept");
    assert!(now["body"].as_str().unwrap().contains("只有员工页。"));
    app.window(cx, |w, _| {
        let body = w.find("lesson-body").label().map(str::to_owned);
        assert!(body.is_some_and(|b| b.contains("只有员工页。")));
    });
}

#[gpui_kit::test]
fn the_sidebar_counts_what_waits(cx: &mut TestAppContext) {
    let items = vec![
        lesson("l_1", "价格带 A$", "proposed"),
        lesson("l_2", "只用英文提交", "proposed"),
        lesson("l_3", "旧的", "kept"),
    ];
    let (app, _) = open(cx, items);
    let label = |app: &support::TestApp, cx: &mut TestAppContext| {
        app.window(cx, |w, _| {
            let l = w.find("sidebar-library");
            l.label().unwrap_or_default().to_owned()
        })
    };
    assert_eq!(label(&app, cx), "资料 2");
    app.go(cx, Route::Home);
    click(&app, "sidebar-library", cx);
    assert_eq!(app.route(cx), Route::Lessons);
    click(&app, "lesson-keep", cx);
    assert_eq!(label(&app, cx), "资料 1");
    click(&app, "lesson-drop", cx);
    assert_eq!(label(&app, cx), "资料");
}

#[gpui_kit::test]
fn a_look_at_another_one_keeps_what_was_typed(cx: &mut TestAppContext) {
    let items = vec![
        lesson("l_1", "价格带 A$", "proposed"),
        lesson("l_2", "只用英文提交", "proposed"),
    ];
    let (app, book) = open(cx, items);
    click(&app, "lesson-edit", cx);
    app.window(cx, |w, cx| w.input("只有员工页。", cx));
    let row = |n: usize, cx: &mut TestAppContext| {
        app.window(cx, |w, cx| w.click(("lesson-row", n), cx));
        cx.run_until_parked();
    };
    row(1, cx);
    assert_eq!(title(&app, cx), "只用英文提交");
    row(0, cx);
    click(&app, "lesson-save", cx);
    let now = book.lock().unwrap()[0].clone();
    assert!(now["body"].as_str().unwrap().contains("只有员工页。"));
    assert_eq!(book.lock().unwrap()[1]["state"], "proposed");
}

#[gpui_kit::test]
fn one_dropped_in_a_terminal_leaves_the_list_when_pressed(cx: &mut TestAppContext) {
    let items = vec![
        lesson("l_1", "价格带 A$", "proposed"),
        lesson("l_2", "只用英文提交", "proposed"),
    ];
    let (app, book) = open(cx, items);
    book.lock().unwrap().remove(0);
    click(&app, "lesson-keep", cx);
    app.window(cx, |w, _| {
        assert!(w.find("lesson-error").label().is_some());
        assert!(w.try_find(("lesson-row", 1_usize)).is_none());
        assert_eq!(w.find("sidebar-library").label(), Some("资料 1"));
    });
}

/// Nobody looked at them before they were given, so a wrong one is found from the task.
#[gpui_kit::test]
fn a_task_shows_the_lessons_it_got_and_leads_to_them(cx: &mut TestAppContext) {
    let items = vec![
        lesson("l_1", "价格带 A$", "kept"),
        lesson("l_2", "只用英文提交", "kept"),
    ];
    let (app, book) = open(cx, items);
    assert_eq!(title(&app, cx), "价格带 A$");
    app.go(cx, Route::task("t_b"));
    cx.run_until_parked();
    let asked = cx.update(|cx| app.store.read(cx).fake_calls());
    assert!(
        asked
            .iter()
            .any(|c| c.method == "lesson.list" && c.params == json!({ "givenTo": "t_b" }))
    );
    app.window(cx, |w, cx| w.click(("detail-lesson", 1_usize), cx));
    cx.run_until_parked();
    assert_eq!(title(&app, cx), "只用英文提交");
    click(&app, "lesson-drop", cx);
    click(&app, "lesson-drop", cx);
    assert_eq!(book.lock().unwrap().len(), 1);
    app.go(cx, Route::task("t_b"));
    cx.run_until_parked();
    app.window(cx, |w, _| {
        assert!(w.try_find(("detail-lesson", 0_usize)).is_some());
        assert!(w.try_find(("detail-lesson", 1_usize)).is_none(), "dropped");
    });
    // Not on the way through this page: the library was opened by itself.
    app.go(cx, Route::Lessons);
    click(&app, "lesson-drop", cx);
    click(&app, "lesson-drop", cx);
    app.go(cx, Route::task("t_b"));
    cx.run_until_parked();
    app.window(cx, |w, _| {
        assert!(w.try_find(("detail-lesson", 0_usize)).is_none(), "dropped");
    });
}

/// Luke 12/24: what the weekly tidy-up removes is listed for him, and he can have it back.
#[gpui_kit::test]
fn what_the_tidy_up_removed_says_why_and_comes_back(cx: &mut TestAppContext) {
    let mut old = lesson("l_2", "旧的收银台", "removed");
    old["removedWhy"] = json!("代码里已经没有了");
    let (app, book) = open(cx, vec![lesson("l_1", "价格带 A$", "kept"), old]);
    app.window(cx, |w, cx| {
        assert_eq!(w.find("sidebar-library").label(), Some("资料"));
        w.click(("lesson-row", 1_usize), cx);
    });
    cx.run_until_parked();
    app.window(cx, |w, _| {
        let why = w.find("lesson-why").label().map(str::to_owned);
        assert!(why.is_some_and(|w| w.ends_with("代码里已经没有了")));
    });
    click(&app, "lesson-keep", cx);
    assert_eq!(book.lock().unwrap()[1]["state"], "kept");
    app.window(cx, |w, _| {
        assert!(w.try_find("lesson-why").is_none());
        assert!(w.try_find("lesson-keep").is_none());
    });
}

/// One click makes a task of a step that could be a script, and takes it off the shelf.
#[gpui_kit::test]
fn a_script_is_handed_to_quoll(cx: &mut TestAppContext) {
    let mut script = lesson("l_1", "登录做成脚本", "kept");
    script["kind"] = json!("script");
    let (app, book) = open(cx, vec![script]);
    app.window(cx, |w, _| assert!(w.try_find("lesson-keep").is_none()));
    click(&app, "lesson-script", cx);
    assert!(book.lock().unwrap().is_empty());
    let said = cx.update(|cx| {
        let calls = app.store.read(cx).fake_calls();
        calls
            .iter()
            .rev()
            .find(|c| c.method == "captain.send")
            .map(|c| c.params["text"].clone())
    });
    let said = said.unwrap();
    assert!(
        said.as_str()
            .unwrap()
            .starts_with("新任务，直接跑：\n\n登录做成脚本"),
        "{said}"
    );
}
