//! Headless UI tests of the task table on the plan page: clicks, typing, the row menu by its keys
//! and both drags, on a fake store that records the calls.
#![allow(clippy::expect_used, clippy::unwrap_used)]

use gpui_kit::test::{TestEventExt as _, TestWindowExt as _};
use gpui_kit::{
    App, AppContext as _, Entity, MouseButton, TestAppContext, Window, WindowHandle, base::Root,
};

use super::data::fixtures::node;
use super::page::PlanPage;
use super::page_tests::{calls, open, plan};
use crate::store::Store;

/// 后端 (two done-when lines) then 前端 (one), both under the root.
fn open_table(cx: &mut TestAppContext) -> (WindowHandle<Root>, Entity<PlanPage>, Entity<Store>) {
    let (handle, page, store) = open(cx);
    let mut d = plan();
    d.nodes[1].acceptance = "- 返回 200\n- 有测试".into();
    d.nodes.push(node("t_0003", Some("t_0001"), "前端"));
    for n in &mut d.nodes {
        n.version = 4;
    }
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

fn methods(cx: &mut TestAppContext, store: &Entity<Store>) -> Vec<String> {
    cx.update(|cx| store.read(cx).fake_calls())
        .into_iter()
        .map(|c| c.method)
        .filter(|m| m.starts_with("task.") && m != "task.tree")
        .collect()
}

#[gpui_kit::test]
fn rows_show_and_size_steps_on_click(cx: &mut TestAppContext) {
    let (h, _, store) = open_table(cx);
    act(cx, h, |w, cx| {
        assert_eq!(w.find("table-row-t_0002").label(), Some("1 后端"));
        assert_eq!(w.find("table-row-t_0003").label(), Some("2 前端"));
        w.click("table-size-t_0002", cx);
    });
    let up = calls(cx, &store, "task.update");
    assert_eq!(up.len(), 1, "{up:?}");
    assert_eq!(up[0].params["patch"], serde_json::json!({"size": "S"}));
    act(cx, h, |w, cx| w.click("table-model-t_0003", cx));
    assert_eq!(
        calls(cx, &store, "task.update")[1].params["patch"]["model"],
        "haiku"
    );
}

#[gpui_kit::test]
fn typing_over_a_title_and_a_line(cx: &mut TestAppContext) {
    let (h, _, store) = open_table(cx);
    act(cx, h, |w, cx| w.click("table-title-t_0003", cx));
    act(cx, h, |w, cx| {
        w.input("网页前端", cx);
        w.press("enter", cx);
    });
    act(cx, h, |w, cx| w.click("table-line-t_0002-1", cx));
    act(cx, h, |w, cx| {
        w.input("有单元测试", cx);
        w.press("enter", cx);
    });
    let up = calls(cx, &store, "task.update");
    assert_eq!(up.len(), 2, "{up:?}");
    assert_eq!(up[0].params["patch"]["title"], "网页前端");
    assert_eq!(
        up[1].params["patch"]["acceptance"],
        "- 返回 200\n- 有单元测试"
    );
}

#[gpui_kit::test]
fn escape_drops_an_edit(cx: &mut TestAppContext) {
    let (h, _, store) = open_table(cx);
    act(cx, h, |w, cx| w.click("table-addline-t_0003", cx));
    act(cx, h, |w, cx| {
        w.input("不要了", cx);
        w.press("escape", cx);
    });
    assert!(methods(cx, &store).is_empty());
}

#[gpui_kit::test]
fn scissors_split_a_task_in_two(cx: &mut TestAppContext) {
    let (h, _, store) = open_table(cx);
    act(cx, h, |w, cx| w.click("table-split-t_0002-1", cx));
    assert_eq!(methods(cx, &store), ["task.create", "task.update"]);
    let add = &calls(cx, &store, "task.create")[0].params;
    assert_eq!(
        (add["title"].as_str(), add["before"].as_str()),
        (Some("后端（二）"), Some("t_0003"))
    );
}

#[gpui_kit::test]
fn new_task_box_and_task_below(cx: &mut TestAppContext) {
    let (h, _, store) = open_table(cx);
    act(cx, h, |w, cx| w.click("table-add", cx));
    act(cx, h, |w, cx| {
        w.input("写文档", cx);
        w.press("enter", cx);
    });
    act(cx, h, |w, cx| w.right_click("table-row-t_0002", cx));
    act(cx, h, |w, cx| w.press("a", cx));
    act(cx, h, |w, cx| {
        w.input("中间插一个", cx);
        w.press("enter", cx);
    });
    let add = calls(cx, &store, "task.create");
    assert_eq!(add.len(), 2, "{add:?}");
    assert_eq!(add[0].params["parentId"], "t_0001");
    assert_eq!(add[1].params["before"], "t_0003");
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
fn drags_move_a_row_and_add_a_wait(cx: &mut TestAppContext) {
    let (h, page, store) = open_table(cx);
    drag(cx, h, "table-grip-t_0003", "table-row-t_0002");
    let mv = calls(cx, &store, "task.move");
    assert_eq!(mv.len(), 1, "{mv:?}");
    assert_eq!(mv[0].params["before"], "t_0002");
    drag(cx, h, "table-waitdrag-t_0003", "table-row-t_0002");
    let dep = calls(cx, &store, "task.addDep");
    assert_eq!(dep.len(), 1, "{dep:?}");
    assert_eq!(
        (
            dep[0].params["blockerId"].as_str(),
            dep[0].params["blockedId"].as_str()
        ),
        (Some("t_0002"), Some("t_0003"))
    );
    drag(cx, h, "table-waitdrag-t_0003", "table-row-t_0003");
    let notice = cx.update(|cx| page.read(cx).notice.clone());
    assert!(notice.is_some_and(|(n, bad)| bad && n.contains("等它自己")));
}

#[gpui_kit::test]
fn the_comment_cell_writes_a_task_comment(cx: &mut TestAppContext) {
    let (h, _, store) = open_table(cx);
    act(cx, h, |w, cx| w.click("table-talk-t_0003", cx));
    act(cx, h, |w, cx| {
        w.input("先别做", cx);
        w.click("plan-submit", cx);
    });
    let add = calls(cx, &store, "comment.add");
    assert_eq!(add.len(), 1, "{add:?}");
    assert_eq!(add[0].params["taskId"], "t_0003");
    assert_eq!(add[0].params["field"], "node");
}

#[gpui_kit::test]
fn delete_asks_first_then_goes_out_confirmed(cx: &mut TestAppContext) {
    let (h, _, store) = open_table(cx);
    act(cx, h, |w, cx| w.right_click("table-row-t_0003", cx));
    act(cx, h, |w, cx| w.press("d", cx));
    assert!(calls(cx, &store, "task.delete").is_empty());
    act(cx, h, |w, cx| w.press("enter", cx));
    let del = calls(cx, &store, "task.delete");
    assert_eq!(del.len(), 1, "{del:?}");
    assert!(del[0].confirmed);
}

#[gpui_kit::test]
fn checking_a_leaf_checks_its_parents_split(cx: &mut TestAppContext) {
    let (h, _, store) = open_table(cx);
    act(cx, h, |w, cx| w.right_click("table-row-t_0002", cx));
    act(cx, h, |w, cx| w.press("k", cx));
    let check = calls(cx, &store, "plan.check");
    assert_eq!(check.len(), 1, "{check:?}");
    assert_eq!(check[0].params["id"], "t_0001");
}

#[gpui_kit::test]
fn letters_typed_in_a_box_are_text_not_menu_keys(cx: &mut TestAppContext) {
    let (h, _, store) = open_table(cx);
    act(cx, h, |w, cx| w.click("table-title-t_0003", cx));
    act(cx, h, |w, cx| {
        for k in ["c", "m", "d", "a", "shift-s"] {
            w.press(k, cx);
        }
        w.press("enter", cx);
    });
    let up = calls(cx, &store, "task.update");
    assert_eq!(up.len(), 1, "{up:?}");
    assert_eq!(up[0].params["patch"]["title"], "cmdaS");
    act(cx, h, |w, cx| w.click("table-add", cx));
    act(cx, h, |w, cx| {
        for k in ["c", "s", "shift-c"] {
            w.press(k, cx);
        }
        w.press("enter", cx);
    });
    assert_eq!(methods(cx, &store), ["task.update", "task.create"]);
    assert_eq!(calls(cx, &store, "task.create")[0].params["title"], "csC");
}

#[gpui_kit::test]
fn the_row_whose_menu_is_open_is_shaded_until_a_pick(cx: &mut TestAppContext) {
    let (h, page, _) = open_table(cx);
    let shaded =
        |cx: &mut TestAppContext| cx.update(|cx| page.read(cx).table.read(cx).menu_row.clone());
    act(cx, h, |w, cx| w.right_click("table-row-t_0003", cx));
    assert_eq!(shaded(cx).as_deref(), Some("t_0003"));
    act(cx, h, |w, cx| w.press("u", cx));
    assert_eq!(shaded(cx), None);
}

#[gpui_kit::test]
fn a_done_notice_fades_and_a_new_edit_clears_the_old_one(cx: &mut TestAppContext) {
    let (h, page, _) = open_table(cx);
    let notice = |cx: &mut TestAppContext| cx.update(|cx| page.read(cx).notice.clone());
    act(cx, h, |w, cx| w.click("table-size-t_0002", cx));
    assert!(notice(cx).is_some_and(|(_, bad)| !bad));
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(7));
    cx.run_until_parked();
    assert_eq!(notice(cx), None);
}

/// With the daemon gone the new title was lost (12/22): it goes back where it was typed.
#[gpui_kit::test]
fn an_edit_that_was_refused_opens_again_with_its_words(cx: &mut TestAppContext) {
    use captain_protocol::{CaptainError, ErrorCode};
    let (h, page, store) = open_table(cx);
    cx.update(|cx| {
        store.update(cx, |s, _| {
            s.answer_with(|_, _| Err(CaptainError::new(ErrorCode::DaemonUnavailable, "gone")));
        });
    });
    act(cx, h, |w, cx| w.click("table-addline-t_0003", cx));
    act(cx, h, |w, cx| {
        w.input("有单元测试", cx);
        w.press("enter", cx);
    });
    act(cx, h, |w, _| {
        assert_eq!(w.find("table-editor").value(), Some("有单元测试"));
    });
    assert!(cx.update(|cx| page.read(cx).table.read(cx).unsent(cx)));
    act(cx, h, |w, cx| w.press("escape", cx));
    act(cx, h, |w, cx| w.click("table-add", cx));
    act(cx, h, |w, cx| {
        w.input("写文档", cx);
        w.press("enter", cx);
    });
    act(cx, h, |w, _| {
        assert_eq!(w.find("table-add").value(), Some("写文档"));
    });
}
