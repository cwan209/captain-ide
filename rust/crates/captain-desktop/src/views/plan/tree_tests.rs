//! Headless UI tests of the plan tree: the node menu (by its keys, as a person would after a
//! right-click) and drag to move.
#![allow(clippy::expect_used, clippy::unwrap_used)]

use gpui_kit::test::{TestEventExt as _, TestWindowExt as _};
use gpui_kit::{
    App, AppContext as _, Entity, MouseButton, TestAppContext, Window, WindowHandle, base::Root,
};

use super::data::fixtures::node;
use super::page::PlanPage;
use super::page_tests::{calls, open, plan};
use crate::store::Store;

/// The page with a second child, `t_0003` 前端, beside `t_0002` 后端.
fn open_tree(cx: &mut TestAppContext) -> (WindowHandle<Root>, Entity<PlanPage>, Entity<Store>) {
    let (handle, page, store) = open(cx);
    let mut d = plan();
    d.nodes.push(node("t_0003", Some("t_0001"), "前端"));
    cx.update(|cx| page.update(cx, |p, cx| p.show(d, cx)));
    cx.run_until_parked();
    (handle, page, store)
}

fn act(cx: &mut TestAppContext, h: WindowHandle<Root>, f: impl FnOnce(&mut Window, &mut App)) {
    cx.update_window(h.into(), |_, w, cx| {
        w.render_frame(cx);
        f(w, cx);
    })
    .unwrap();
    cx.run_until_parked();
}

#[gpui_kit::test]
fn the_node_menu_sets_the_model(cx: &mut TestAppContext) {
    let (h, _, store) = open_tree(cx);
    act(cx, h, |w, cx| w.right_click("plan-node-t_0002", cx));
    act(cx, h, |w, cx| w.press("2", cx));
    let up = calls(cx, &store, "task.update");
    assert_eq!(up.len(), 1, "{up:?}");
    assert_eq!(up[0].params["id"], "t_0002");
    assert_eq!(up[0].params["patch"]["model"], "sonnet");
}

#[gpui_kit::test]
fn commenting_on_a_node_sends_a_node_comment(cx: &mut TestAppContext) {
    let (h, _, store) = open_tree(cx);
    act(cx, h, |w, cx| w.right_click("plan-node-t_0002", cx));
    act(cx, h, |w, cx| w.press("c", cx));
    act(cx, h, |w, cx| {
        w.input("太大了，再拆", cx);
        w.click("plan-submit", cx);
    });
    let add = calls(cx, &store, "comment.add");
    assert_eq!(add.len(), 1, "{add:?}");
    let p = &add[0].params;
    assert_eq!(
        (
            p["taskId"].as_str(),
            p["field"].as_str(),
            p["body"].as_str()
        ),
        (Some("t_0002"), Some("node"), Some("太大了，再拆"))
    );
}

#[gpui_kit::test]
fn delete_asks_first_then_goes_out_confirmed(cx: &mut TestAppContext) {
    let (h, _, store) = open_tree(cx);
    act(cx, h, |w, cx| w.right_click("plan-node-t_0003", cx));
    act(cx, h, |w, cx| w.press("d", cx));
    assert!(calls(cx, &store, "task.delete").is_empty());
    act(cx, h, |w, cx| w.press("enter", cx));
    let del = calls(cx, &store, "task.delete");
    assert_eq!(del.len(), 1, "{del:?}");
    assert!(del[0].confirmed);
    assert_eq!(del[0].params["id"], "t_0003");
}

fn drag(cx: &mut TestAppContext, h: WindowHandle<Root>, from: &'static str, onto: &'static str) {
    act(cx, h, |w, cx| {
        let a = w.find(from).bounds().center();
        let b = w.find(onto).bounds().center();
        w.pointer_down(a, MouseButton::Left, cx);
        w.pointer_move(b, Some(MouseButton::Left), cx);
        w.pointer_move(b, Some(MouseButton::Left), cx);
        w.pointer_up(b, MouseButton::Left, cx);
    });
}

#[gpui_kit::test]
fn dragging_a_node_onto_another_moves_it(cx: &mut TestAppContext) {
    let (h, _, store) = open_tree(cx);
    drag(cx, h, "plan-node-t_0003", "plan-node-t_0002");
    let mv = calls(cx, &store, "task.move");
    assert_eq!(mv.len(), 1, "{mv:?}");
    assert_eq!(
        (
            mv[0].params["id"].as_str(),
            mv[0].params["newParentId"].as_str()
        ),
        (Some("t_0003"), Some("t_0002"))
    );
}

#[gpui_kit::test]
fn dragging_a_node_under_itself_says_why_not(cx: &mut TestAppContext) {
    let (h, page, store) = open_tree(cx);
    drag(cx, h, "plan-node-t_0001", "plan-node-t_0002");
    assert!(calls(cx, &store, "task.move").is_empty());
    let notice = cx.update(|cx| page.read(cx).notice.clone());
    assert!(
        notice.is_some_and(|(n, bad)| bad && n.contains("自己下面")),
        "the page says why"
    );
}

#[gpui_kit::test]
fn checking_a_leaf_checks_its_parents_split(cx: &mut TestAppContext) {
    let (h, _, store) = open_tree(cx);
    act(cx, h, |w, cx| w.right_click("plan-node-t_0002", cx));
    act(cx, h, |w, cx| w.press("k", cx));
    let check = calls(cx, &store, "plan.check");
    assert_eq!(check.len(), 1, "{check:?}");
    assert_eq!(check[0].params["id"], "t_0001");
}
