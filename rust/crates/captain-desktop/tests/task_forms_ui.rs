//! Headless UI tests of the task menu's dialogs: open one, press its buttons, check the calls it
//! hands to the page.
#![cfg(any(target_os = "macos", captain_desktop_linux))]
#![allow(clippy::expect_used, clippy::unwrap_used)]

use std::cell::RefCell;
use std::rc::Rc;

use captain_desktop::store::model::{Data, Node, Run};
use captain_desktop::views::task::forms_view::{
    Send, open_child, open_edit, open_pick, open_rerun,
};
use captain_desktop::views::task::menu::calls::{Call, Pick};
use gpui_kit::{
    AppContext as _, Context, IntoElement, Render, TestAppContext, Window, WindowHandle,
    base::Root, div, prelude::*, px, size, test::TestWindowExt as _,
};
use serde_json::json;

fn node(id: &str, parent: Option<&str>, title: &str) -> Node {
    Node {
        id: id.into(),
        title: title.into(),
        parent_id: parent.map(Into::into),
        intent: "todo".into(),
        phase: "approved".into(),
        version: 7,
        ..Node::default()
    }
}

fn data() -> Data {
    let mut d = Data {
        nodes: vec![
            node("t_1", None, "登录"),
            node("t_2", Some("t_1"), "后端"),
            node("t_3", Some("t_1"), "前端"),
        ],
        ..Data::default()
    };
    d.nodes[2].current_run_id = Some("r_1".into());
    d.runs.insert(
        "r_1".into(),
        Run {
            id: "r_1".into(),
            task_id: Some("t_3".into()),
            state: "exited".into(),
            model: "sonnet".into(),
            ..Run::default()
        },
    );
    d
}

struct Blank;

impl Render for Blank {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full()
    }
}

type Sent = Rc<RefCell<Vec<Call>>>;

fn open(cx: &mut TestAppContext) -> (WindowHandle<Root>, Sent, Send) {
    cx.update(gpui_kit::init);
    let window = cx.open_window(
        size(px(800.), px(700.)),
        |window, cx: &mut Context<Root>| {
            let view = cx.new(|_| Blank);
            Root::new(view, window, cx)
        },
    );
    cx.run_until_parked();
    let sent: Sent = Rc::default();
    let s = Rc::clone(&sent);
    let to_page: Send = Rc::new(move |calls, _, _| s.borrow_mut().extend(calls));
    (window, sent, to_page)
}

fn methods(sent: &Sent) -> Vec<&'static str> {
    sent.borrow().iter().map(|c| c.method).collect()
}

#[gpui_kit::test]
fn rerun_starts_with_the_last_model(cx: &mut TestAppContext) {
    let (handle, sent, to_page) = open(cx);
    let d = data();
    cx.update_window(handle.into(), |_, window, cx| {
        open_rerun(&d, &d.nodes[2], to_page, window, cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click("form-ok", cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(methods(&sent), ["run.start"]);
    assert_eq!(
        sent.borrow()[0].params,
        json!({"taskId": "t_3", "model": "sonnet"})
    );
}

#[gpui_kit::test]
fn child_needs_a_title_then_creates(cx: &mut TestAppContext) {
    let (handle, sent, to_page) = open(cx);
    let d = data();
    cx.update_window(handle.into(), |_, window, cx| {
        open_child(&d.nodes[0], to_page, window, cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click("form-ok", cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert!(sent.borrow().is_empty(), "no title, nothing sent");
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click("form-title", cx);
        window.input("写文档", cx);
        window.click("form-ok", cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(
        sent.borrow()[0].params,
        json!({"title": "写文档", "parentId": "t_1"})
    );
}

#[gpui_kit::test]
fn edit_saves_only_the_changed_field_against_the_opened_version(cx: &mut TestAppContext) {
    let (handle, sent, to_page) = open(cx);
    let d = data();
    cx.update_window(handle.into(), |_, window, cx| {
        open_edit(&d.nodes[1], to_page, window, cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click("form-effort", cx);
        window.input("high", cx);
        window.click("form-ok", cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(methods(&sent), ["task.update"]);
    assert_eq!(
        sent.borrow()[0].params,
        json!({"id": "t_2", "expectVersion": 7, "patch": {"effort": "high"}})
    );
}

#[gpui_kit::test]
fn the_move_picker_greys_refused_targets(cx: &mut TestAppContext) {
    let (handle, sent, to_page) = open(cx);
    let d = data();
    cx.update_window(handle.into(), |_, window, cx| {
        open_pick(&d, &d.nodes[1], Pick::Move, to_page, window, cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click("pick-t_1", cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert!(sent.borrow().is_empty(), "its own parent is greyed");
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click("pick-t_3", cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(
        sent.borrow()[0].params,
        json!({"id": "t_2", "expectVersion": 7, "newParentId": "t_3"})
    );
}

/// Clicks a box of the open form, types and presses Enter. Whether the form is still open.
fn enter_in(
    cx: &mut TestAppContext,
    handle: WindowHandle<Root>,
    id: &'static str,
    text: &str,
) -> bool {
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click(id, cx);
        window.input(text, cx);
        window.press("enter", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(1));
    cx.run_until_parked();
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        window.try_find(id).is_some()
    })
    .unwrap()
}

/// Enter closed the box and dropped the title (12/22).
#[gpui_kit::test]
fn enter_adds_the_child(cx: &mut TestAppContext) {
    let (handle, sent, to_page) = open(cx);
    let d = data();
    cx.update_window(handle.into(), |_, window, cx| {
        open_child(&d.nodes[0], to_page, window, cx);
    })
    .unwrap();
    // Not typed into a box (a held Enter that opened the form): nothing sent, still open.
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        window.press("enter", cx);
    })
    .unwrap();
    assert!(enter_in(cx, handle, "form-title", " "), "no title: stays");
    assert!(sent.borrow().is_empty());
    assert!(!enter_in(cx, handle, "form-title", "写文档"));
    assert_eq!(methods(&sent), ["task.create"]);
    assert_eq!(sent.borrow()[0].params["title"], "写文档");
}

#[gpui_kit::test]
fn enter_saves_the_edit_and_reruns(cx: &mut TestAppContext) {
    let (handle, sent, to_page) = open(cx);
    let d = data();
    let first = Rc::clone(&to_page);
    cx.update_window(handle.into(), |_, window, cx| {
        open_edit(&d.nodes[1], first, window, cx);
    })
    .unwrap();
    assert!(!enter_in(cx, handle, "form-effort", "high"));
    assert_eq!(sent.borrow()[0].params["patch"], json!({"effort": "high"}));
    cx.update_window(handle.into(), |_, window, cx| {
        open_rerun(&d, &d.nodes[2], to_page, window, cx);
    })
    .unwrap();
    assert!(!enter_in(cx, handle, "form-model", ""));
    assert_eq!(methods(&sent), ["task.update", "run.start"]);
}
