//! Headless test of a task whose brief is too long for the list of all tasks: its page and its edit
//! form read the whole of it.
#![cfg(any(target_os = "macos", captain_desktop_linux))]
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod support;

use std::rc::Rc;

use captain_desktop::app::routes::Route;
use captain_desktop::store::model::{Data, Node};
use captain_desktop::views::sidebar::menu;
use captain_desktop::views::task::menu::Item;
use gpui_kit::TestAppContext;
use gpui_kit::test::TestWindowExt as _;
use serde_json::json;

const WHOLE: &str = "日志的开头，还有后面的很多行";

fn listed(version: u64) -> Data {
    let mut data = support::sample();
    if let Some(n) = data.nodes.iter_mut().find(|n| n.id == "t_b") {
        n.brief = "日志的开头".into();
        n.text_cut = true;
        n.version = version;
    }
    data
}

fn open(cx: &mut TestAppContext) -> support::TestApp {
    let app = support::open(cx, listed(3));
    cx.update(|cx| {
        app.store.update(cx, |s, _| {
            s.answer_with(|method, _| {
                Ok(if method == "task.get" {
                    json!({"task": {"id": "t_b", "title": "写测试", "brief": WHOLE, "version": 3}})
                } else {
                    json!({})
                })
            });
        });
    });
    app
}

fn shown(app: &support::TestApp, cx: &mut TestAppContext) -> Node {
    cx.update(|cx| app.store.read(cx).data().node("t_b").cloned().unwrap())
}

fn reads(app: &support::TestApp, cx: &mut TestAppContext) -> usize {
    let calls = app.calls(cx);
    calls.iter().filter(|c| c.method == "task.get").count()
}

#[gpui_kit::test]
fn a_tasks_page_reads_its_whole_brief_once(cx: &mut TestAppContext) {
    let app = open(cx);
    app.go(cx, Route::task("t_b"));
    let n = shown(&app, cx);
    assert_eq!((n.brief.as_str(), n.text_cut), (WHOLE, false));
    app.set_data(cx, listed(3));
    assert_eq!(shown(&app, cx).brief, WHOLE);
    assert_eq!(reads(&app, cx), 1);
    // Changed since: the text we have stays up, marked, while the new one is read.
    app.set_data(cx, listed(4));
    let n = shown(&app, cx);
    assert_eq!((n.brief.as_str(), n.text_cut), (WHOLE, true));
    assert_eq!(reads(&app, cx), 2);
}

#[gpui_kit::test]
fn the_edit_form_opens_on_the_whole_brief(cx: &mut TestAppContext) {
    let app = open(cx);
    app.window(cx, |w, cx| {
        let say: menu::Say = Rc::new(|_, _, _| {});
        menu::pick(&say, &app.store, "t_b", Item::Edit, w, cx);
    });
    cx.run_until_parked();
    assert_eq!(reads(&app, cx), 1);
    app.window(cx, |w, _| assert!(w.try_find("form-ok").is_some()));
}
