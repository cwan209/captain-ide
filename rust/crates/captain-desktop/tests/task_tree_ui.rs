//! Headless UI tests of the task page's tree list: real pointer and key events through GPUI's
//! test platform, checked against the events the list emits.
#![cfg(any(target_os = "macos", captain_desktop_linux))]
#![allow(clippy::expect_used, clippy::unwrap_used)]

use std::rc::Rc;

use captain_desktop::store::model::{Data, Node, Run};
use captain_desktop::views::task::menu::Item;
use captain_desktop::views::task::tree_list::{TreeEvent, TreeList};
use gpui_kit::{
    AppContext as _, Context, Entity, IntoElement, MouseButton, Render, Subscription,
    TestAppContext, Window, WindowHandle,
    base::Root,
    div,
    prelude::*,
    px, size,
    test::{TestEventExt as _, TestQueryExt as _, TestWindowExt as _},
};

fn node(id: &str, parent: Option<&str>, title: &str) -> Node {
    Node {
        id: id.into(),
        title: title.into(),
        parent_id: parent.map(Into::into),
        display_state: "todo".into(),
        intent: "todo".into(),
        phase: "approved".into(),
        ..Node::default()
    }
}

fn data() -> Data {
    let mut d = Data {
        nodes: vec![
            node("t_1", None, "登录"),
            node("t_2", Some("t_1"), "后端"),
            node("t_4", Some("t_2"), "写测试"),
            node("t_3", Some("t_1"), "前端"),
        ],
        ..Data::default()
    };
    d.nodes[3].display_state = "running".into();
    d.nodes[3].current_run_id = Some("r_1".into());
    d.runs.insert(
        "r_1".into(),
        Run {
            id: "r_1".into(),
            task_id: Some("t_3".into()),
            state: "working".into(),
            role: "worker".into(),
            model: "sonnet".into(),
            ..Run::default()
        },
    );
    d
}

struct Host {
    list: Entity<TreeList>,
    seen: Vec<TreeEvent>,
    _sub: Subscription,
}

impl Render for Host {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(self.list.clone())
    }
}

fn open(cx: &mut TestAppContext) -> (WindowHandle<Root>, Entity<Host>) {
    cx.update(gpui_kit::init);
    let mut host = None;
    let window = cx.open_window(
        size(px(480.), px(400.)),
        |window, cx: &mut Context<Root>| {
            let view = cx.new(|cx| {
                let list = cx.new(|cx| TreeList::new(Rc::new(data()), "t_1", cx));
                let sub = cx.subscribe(&list, |host: &mut Host, _, ev: &TreeEvent, _| {
                    host.seen.push(ev.clone());
                });
                Host {
                    list,
                    seen: Vec::new(),
                    _sub: sub,
                }
            });
            host = Some(view.clone());
            Root::new(view, window, cx)
        },
    );
    cx.run_until_parked();
    (window, host.expect("the window ran its builder"))
}

fn seen(host: &Entity<Host>, cx: &mut TestAppContext) -> Vec<TreeEvent> {
    cx.update(|cx| host.read(cx).seen.clone())
}

#[gpui_kit::test]
fn rows_show_in_tree_order_with_status_labels(cx: &mut TestAppContext) {
    let (handle, _) = open(cx);
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        let top = |id: &str| window.find(format!("task-row-{id}")).bounds().top();
        assert!(top("t_1") < top("t_2") && top("t_2") < top("t_4") && top("t_4") < top("t_3"));
        assert_eq!(
            window.find("task-row-t_3").label(),
            Some("前端 进行中"),
            "title and state read without colour"
        );
    })
    .unwrap();
}

#[gpui_kit::test]
fn click_selects_double_click_opens_and_arrows_move(cx: &mut TestAppContext) {
    let (handle, host) = open(cx);
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click("task-row-t_2", cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(seen(&host, cx), [TreeEvent::Select("t_2".into())]);
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        window.press("down", cx);
        window.press("enter", cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(
        seen(&host, cx)[1..],
        [
            TreeEvent::Select("t_4".into()),
            TreeEvent::Open("t_4".into())
        ]
    );
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        window.double_click("task-row-t_3", cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(seen(&host, cx).last(), Some(&TreeEvent::Open("t_3".into())));
}

#[gpui_kit::test]
fn folding_hides_children(cx: &mut TestAppContext) {
    let (handle, host) = open(cx);
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click("task-fold-t_2", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("task-row-t_4").is_none());
        assert!(window.try_find("task-row-t_3").is_some());
    })
    .unwrap();
    assert!(seen(&host, cx).is_empty(), "folding is not a selection");
}

#[gpui_kit::test]
fn right_click_menu_picks_an_entry(cx: &mut TestAppContext) {
    let (handle, host) = open(cx);
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        window.right_click("task-row-t_2", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        let at = window
            .find_by_label("验收（跑 verifier）")
            .bounds()
            .center();
        window.pointer_down(at, MouseButton::Left, cx);
        window.pointer_up(at, MouseButton::Left, cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(
        seen(&host, cx).last(),
        Some(&TreeEvent::Menu("t_2".into(), Item::Verify))
    );
}

#[gpui_kit::test]
fn new_data_keeps_the_selection_or_falls_back_to_the_root(cx: &mut TestAppContext) {
    let (handle, host) = open(cx);
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click("task-row-t_4", cx);
    })
    .unwrap();
    cx.run_until_parked();
    let list = cx.update(|cx| host.read(cx).list.clone());
    let mut gone = data();
    gone.nodes.retain(|n| n.id != "t_4");
    cx.update(|cx| list.update(cx, |l, cx| l.set_data(Rc::new(gone), cx)));
    cx.update(|cx| assert_eq!(list.read(cx).selected(), "t_1"));
}
