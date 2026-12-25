//! Headless UI tests of the task menu's dialogs: open one, press its buttons, check the calls it
//! hands to the page.
#![cfg(any(target_os = "macos", captain_desktop_linux))]
#![allow(clippy::expect_used, clippy::unwrap_used)]

use std::cell::RefCell;
use std::rc::Rc;

use captain_desktop::store::Store;
use captain_desktop::store::model::{Data, Node, Run};
use captain_desktop::views::task::form_state::{FormSend, Tell};
use captain_desktop::views::task::forms_view::{
    Send, open_child, open_edit, open_pick, open_rerun,
};
use captain_desktop::views::task::menu::calls::{Call, Pick};
use gpui_kit::{
    AppContext as _, Context, Entity, IntoElement, Render, TestAppContext, Window, WindowHandle,
    base::Root,
    div,
    prelude::*,
    px, size,
    test::{TestEventExt as _, TestWindowExt as _},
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

/// The page behind a form: takes its calls and says at once that they worked.
fn form_page(sent: &Sent) -> FormSend {
    let s = Rc::clone(sent);
    Rc::new(move |calls, tell, window, cx| {
        s.borrow_mut().extend(calls);
        tell(Ok(()), window, cx);
    })
}

/// A page that answers later.
fn slow_page(sent: &Sent) -> (FormSend, Rc<RefCell<Vec<Tell>>>) {
    let (s, tells) = (Rc::clone(sent), Rc::<RefCell<Vec<Tell>>>::default());
    let t = Rc::clone(&tells);
    let page: FormSend = Rc::new(move |calls, tell, _, _| {
        s.borrow_mut().extend(calls);
        t.borrow_mut().push(tell);
    });
    (page, tells)
}

fn store(cx: &mut TestAppContext) -> Entity<Store> {
    cx.update(|cx| cx.new(|_| Store::fake(data())))
}

fn methods(sent: &Sent) -> Vec<&'static str> {
    sent.borrow().iter().map(|c| c.method).collect()
}

#[gpui_kit::test]
fn rerun_starts_with_the_last_model(cx: &mut TestAppContext) {
    let (handle, sent, _) = open(cx);
    let (to_page, st) = (form_page(&sent), store(cx));
    let d = data();
    cx.update_window(handle.into(), |_, window, cx| {
        open_rerun(&st, &d.nodes[2], to_page, window, cx);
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
fn a_typed_model_replaces_the_last_one(cx: &mut TestAppContext) {
    let (handle, sent, _) = open(cx);
    let (to_page, st) = (form_page(&sent), store(cx));
    let d = data();
    cx.update_window(handle.into(), |_, window, cx| {
        open_rerun(&st, &d.nodes[2], to_page, window, cx);
    })
    .unwrap();
    for _ in 0..3 {
        cx.run_until_parked();
        cx.update_window(handle.into(), |_, window, cx| {
            window.render_frame(cx);
            window.simulate_next_frame(cx);
        })
        .unwrap();
    }
    cx.update_window(handle.into(), |_, window, cx| {
        window.input("haiku", cx);
        window.press("enter", cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(sent.borrow()[0].params["model"], "haiku");
}

#[gpui_kit::test]
fn child_needs_a_title_then_creates(cx: &mut TestAppContext) {
    let (handle, sent, _) = open(cx);
    let to_page = form_page(&sent);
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
    let (handle, sent, _) = open(cx);
    let (to_page, st) = (form_page(&sent), store(cx));
    let d = data();
    cx.update_window(handle.into(), |_, window, cx| {
        open_edit(&st, &d.nodes[1], to_page, window, cx);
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

/// Enter only closed the picker, though a row looked chosen; the arrows did nothing.
#[gpui_kit::test]
fn the_picker_works_from_the_keyboard(cx: &mut TestAppContext) {
    let (handle, sent, to_page) = open(cx);
    let mut d = data();
    d.nodes.push(node("t_4", Some("t_1"), "文档"));
    let keys = |cx: &mut TestAppContext, keys: &[&'static str]| {
        for key in keys {
            cx.update_window(handle.into(), |_, window, cx| {
                window.render_frame(cx);
                window.press(key, cx);
            })
            .unwrap();
            cx.run_until_parked();
        }
    };
    for (pressed, parent) in [
        (&["enter"][..], "t_3"),
        (&["down", "down", "enter"], "t_4"),
        (&["down", "up", "up", "enter"], "t_3"),
    ] {
        cx.update_window(handle.into(), |_, window, cx| {
            open_pick(&d, &d.nodes[1], Pick::Move, to_page.clone(), window, cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(1));
        keys(cx, pressed);
        let last = sent.borrow_mut().pop().expect("moved");
        assert_eq!(last.params["newParentId"], parent, "{pressed:?}");
        assert!(sent.borrow().is_empty(), "once");
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(1));
        cx.run_until_parked();
    }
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
    let (handle, sent, _) = open(cx);
    let to_page = form_page(&sent);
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
    let (handle, sent, _) = open(cx);
    let (to_page, st) = (form_page(&sent), store(cx));
    let d = data();
    let first = Rc::clone(&to_page);
    cx.update_window(handle.into(), |_, window, cx| {
        open_edit(&st, &d.nodes[1], first, window, cx);
    })
    .unwrap();
    assert!(!enter_in(cx, handle, "form-effort", "high"));
    assert_eq!(sent.borrow()[0].params["patch"], json!({"effort": "high"}));
    cx.update_window(handle.into(), |_, window, cx| {
        open_rerun(&st, &d.nodes[2], to_page, window, cx);
    })
    .unwrap();
    assert!(!enter_in(cx, handle, "form-model", ""));
    assert_eq!(methods(&sent), ["task.update", "run.start"]);
}

/// Whether the open form shows `id`, and its words.
fn says(cx: &mut TestAppContext, handle: WindowHandle<Root>, id: &'static str) -> Option<String> {
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        let found = window.try_find(id)?;
        found.label().or(found.value()).map(str::to_owned)
    })
    .unwrap()
}

#[gpui_kit::test]
fn typing_at_once_goes_on_after_the_title(cx: &mut TestAppContext) {
    let (handle, sent, _) = open(cx);
    let (to_page, st) = (form_page(&sent), store(cx));
    let d = data();
    let title = d.nodes[1].title.clone();
    cx.update_window(handle.into(), |_, window, cx| {
        open_edit(&st, &d.nodes[1], to_page, window, cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        window.input("（二）", cx);
        window.press("enter", cx);
    })
    .unwrap();
    assert_eq!(
        sent.borrow()[0].params["patch"]["title"],
        format!("{title}（二）")
    );
}

/// Closed before the daemon answered, a conflict or a stopped daemon lost everything typed (12/22).
#[gpui_kit::test]
fn an_edit_stays_open_until_it_is_saved(cx: &mut TestAppContext) {
    let (handle, sent, _) = open(cx);
    let (st, (to_page, tells)) = (store(cx), slow_page(&sent));
    let d = data();
    cx.update_window(handle.into(), |_, window, cx| {
        open_edit(&st, &d.nodes[1], to_page, window, cx);
    })
    .unwrap();
    let answer = |cx: &mut TestAppContext, how: Result<(), String>| {
        let tell = tells.borrow_mut().pop().expect("sent");
        let shown = cx
            .update_window(handle.into(), |_, window, cx| tell(how, window, cx))
            .unwrap();
        cx.run_until_parked();
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(1));
        cx.run_until_parked();
        shown
    };
    assert!(enter_in(cx, handle, "form-effort", "high"), "not saved yet");
    assert!(enter_in(cx, handle, "form-effort", ""));
    assert_eq!(sent.borrow().len(), 1, "sent once while it waits");
    // A click beside it does not throw the words away.
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        let at = gpui_kit::point(px(10.), px(690.));
        window.pointer_down(at, gpui_kit::MouseButton::Left, cx);
        window.pointer_up(at, gpui_kit::MouseButton::Left, cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(says(cx, handle, "form-moved"), None);

    // Someone else wrote the task meanwhile.
    cx.update(|cx| {
        st.update(cx, |s, cx| {
            let mut d = data();
            d.nodes[1].version = 9;
            s.set_data(d, cx);
        });
    });
    assert!(answer(cx, Err("改不了：版本变了".into())));
    let why = says(cx, handle, "form-refused").expect("says why");
    assert!(why.contains("版本变了"));
    assert!(says(cx, handle, "form-moved").is_some());
    assert!(enter_in(cx, handle, "form-effort", ""));
    assert_eq!(
        sent.borrow()[1].params,
        json!({"id": "t_2", "expectVersion": 9, "patch": {"effort": "high"}})
    );
    assert!(answer(cx, Ok(())));
    assert_eq!(says(cx, handle, "form-effort"), None, "saved: closed");
}

/// A form closed by hand cannot say why its calls failed: the page does.
#[gpui_kit::test]
fn a_cancelled_form_leaves_the_failure_to_the_page(cx: &mut TestAppContext) {
    let (handle, sent, _) = open(cx);
    let (to_page, tells) = slow_page(&sent);
    let d = data();
    for by_key in [false, true] {
        let to_page = Rc::clone(&to_page);
        cx.update_window(handle.into(), |_, window, cx| {
            open_child(&d.nodes[0], to_page, window, cx);
        })
        .unwrap();
        assert!(enter_in(cx, handle, "form-title", "写文档"));
        cx.update_window(handle.into(), |_, window, cx| {
            window.render_frame(cx);
            if by_key {
                window.press("escape", cx);
            } else {
                window.click("form-cancel", cx);
            }
        })
        .unwrap();
        cx.run_until_parked();
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(1));
        cx.run_until_parked();
        assert_eq!(says(cx, handle, "form-title"), None);
        let tell = tells.borrow_mut().pop().expect("sent");
        let shown = cx
            .update_window(handle.into(), |_, w, cx| tell(Err("gone".into()), w, cx))
            .unwrap();
        assert!(!shown);
    }
}

/// One Escape threw away a brief that was being written, without a word.
#[gpui_kit::test]
fn escape_asks_before_it_throws_a_form_away(cx: &mut TestAppContext) {
    let (handle, sent, _) = open(cx);
    let (to_page, st) = (form_page(&sent), store(cx));
    let d = data();
    let press = |cx: &mut TestAppContext, text: &str| {
        cx.update_window(handle.into(), |_, window, cx| {
            window.render_frame(cx);
            if !text.is_empty() {
                window.input(text, cx);
            }
            window.press("escape", cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(1));
        cx.run_until_parked();
    };
    for edit in [true, false] {
        for typed in [false, true] {
            let (st, to_page) = (st.clone(), Rc::clone(&to_page));
            cx.update_window(handle.into(), |_, window, cx| {
                if edit {
                    open_edit(&st, &d.nodes[1], to_page, window, cx);
                } else {
                    open_child(&d.nodes[0], to_page, window, cx);
                }
            })
            .unwrap();
            cx.run_until_parked();
            cx.update_window(handle.into(), |_, window, cx| {
                window.render_frame(cx);
                window.click("form-title", cx);
            })
            .unwrap();
            if typed {
                for text in ["写文档", "二"] {
                    press(cx, text);
                    assert!(says(cx, handle, "form-title").is_some(), "{edit}");
                    let asks = says(cx, handle, "form-leaving").expect("asks");
                    assert!(asks.contains("再按一次 Esc"));
                }
            }
            press(cx, "");
            assert_eq!(says(cx, handle, "form-title"), None, "{edit} {typed}");
        }
    }
    assert!(sent.borrow().is_empty());
}
