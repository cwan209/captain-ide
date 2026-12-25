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
pub(super) fn open_table(
    cx: &mut TestAppContext,
) -> (WindowHandle<Root>, Entity<PlanPage>, Entity<Store>) {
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

/// Done-when, size and model are behind each row's arrow.
fn open_rows(cx: &mut TestAppContext, h: WindowHandle<Root>) {
    for id in ["table-fold-t_0002", "table-fold-t_0003"] {
        act(cx, h, |w, cx| w.click(id, cx));
    }
}

pub(super) fn act(
    cx: &mut TestAppContext,
    h: WindowHandle<Root>,
    f: impl FnOnce(&mut Window, &mut App),
) {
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
    // Tall enough for two opened tasks.
    cx.simulate_window_resize(
        h.into(),
        gpui_kit::size(gpui_kit::px(1200.), gpui_kit::px(1000.)),
    );
    open_rows(cx, h);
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
    open_rows(cx, h);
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
    open_rows(cx, h);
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
    open_rows(cx, h);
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
        w.click("plan-note-send", cx);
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
    act(cx, h, |w, cx| w.press("tab", cx));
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
    open_rows(cx, h);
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
    cx.simulate_window_resize(
        h.into(),
        gpui_kit::size(gpui_kit::px(1200.), gpui_kit::px(1000.)),
    );
    open_rows(cx, h);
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
    // Closed again, for the box below to be on screen.
    open_rows(cx, h);
    act(cx, h, |w, cx| w.click("table-add", cx));
    act(cx, h, |w, cx| {
        w.input("写文档", cx);
        w.press("enter", cx);
    });
    act(cx, h, |w, _| {
        assert_eq!(w.find("table-add").value(), Some("写文档"));
    });
}

/// The tree is read again with `change` made to it, as after an edit from elsewhere.
fn elsewhere(
    cx: &mut TestAppContext,
    page: &Entity<PlanPage>,
    change: impl FnOnce(&mut super::data::PlanData),
) {
    cx.update(|cx| {
        page.update(cx, |p, cx| {
            let mut d = p.data.clone();
            change(&mut d);
            p.show(d, cx);
        });
    });
    cx.run_until_parked();
}

fn notice(cx: &mut TestAppContext, page: &Entity<PlanPage>) -> Option<String> {
    cx.update(|cx| page.read(cx).notice.clone()).map(|(n, _)| n)
}

#[gpui_kit::test]
fn a_line_edit_follows_its_line_when_another_is_put_above_it(cx: &mut TestAppContext) {
    let (h, page, store) = open_table(cx);
    open_rows(cx, h);
    act(cx, h, |w, cx| w.click("table-line-t_0002-1", cx));
    act(cx, h, |w, cx| w.input("有单元测试", cx));
    elsewhere(cx, &page, |d| {
        d.nodes[1].acceptance = "- 新来的\n- 返回 200\n- 有测试".into();
    });
    act(cx, h, |w, cx| w.press("enter", cx));
    let up = calls(cx, &store, "task.update");
    assert_eq!(
        up[0].params["patch"]["acceptance"],
        "- 新来的\n- 返回 200\n- 有单元测试"
    );
}

#[gpui_kit::test]
fn an_edit_of_a_line_that_is_gone_becomes_a_new_line(cx: &mut TestAppContext) {
    let (h, page, store) = open_table(cx);
    open_rows(cx, h);
    act(cx, h, |w, cx| w.click("table-line-t_0002-1", cx));
    act(cx, h, |w, cx| w.input("有单元测试", cx));
    elsewhere(cx, &page, |d| {
        d.nodes[1].acceptance = "- 返回 200\n- 别人写的".into();
    });
    assert!(notice(cx, &page).is_some_and(|n| n.contains("「有测试」")));
    act(cx, h, |w, cx| w.press("enter", cx));
    let up = calls(cx, &store, "task.update");
    assert_eq!(
        up[0].params["patch"]["acceptance"],
        "- 返回 200\n- 别人写的\n- 有单元测试"
    );
}

#[gpui_kit::test]
fn a_title_changed_elsewhere_is_not_undone_unseen(cx: &mut TestAppContext) {
    let (h, page, store) = open_table(cx);
    // Opened and left as it was: Enter must not put the old title back.
    act(cx, h, |w, cx| w.click("table-title-t_0003", cx));
    elsewhere(cx, &page, |d| d.nodes[2].title = "网页".into());
    act(cx, h, |w, cx| w.press("enter", cx));
    assert!(calls(cx, &store, "task.update").is_empty());
    // Typed over: the person is told what it says now.
    act(cx, h, |w, cx| w.click("table-title-t_0003", cx));
    act(cx, h, |w, cx| w.input("前端页面", cx));
    elsewhere(cx, &page, |d| d.nodes[2].title = "网站".into());
    assert!(notice(cx, &page).is_some_and(|n| n.contains("「网站」")));
    // Deleted: the words are in the notice.
    elsewhere(cx, &page, |d| {
        d.nodes.remove(2);
    });
    assert!(notice(cx, &page).is_some_and(|n| n.contains("前端页面")));
}

#[gpui_kit::test]
fn a_half_written_comment_stays_with_its_task(cx: &mut TestAppContext) {
    let (h, _, store) = open_table(cx);
    act(cx, h, |w, cx| w.click("table-talk-t_0002", cx));
    act(cx, h, |w, cx| w.input("给后端的话", cx));
    // The box stays until its words are sent, and no key approves the plan.
    act(cx, h, |w, cx| w.click("table-talk-t_0003", cx));
    act(cx, h, |w, cx| w.press("ctrl-enter", cx));
    assert!(calls(cx, &store, "plan.approve").is_empty());
    act(cx, h, |w, cx| w.press("enter", cx));
    act(cx, h, |w, cx| w.click("table-talk-t_0003", cx));
    act(cx, h, |w, cx| w.input("给前端的话", cx));
    act(cx, h, |w, cx| w.press("enter", cx));
    let sent: Vec<_> = calls(cx, &store, "comment.add")
        .iter()
        .map(|c| (c.params["taskId"].clone(), c.params["body"].clone()))
        .collect();
    assert_eq!(
        sent,
        [
            ("t_0002".into(), "给后端的话".into()),
            ("t_0003".into(), "给前端的话".into())
        ]
    );
}

#[gpui_kit::test]
fn a_task_that_changed_under_the_question_is_not_deleted(cx: &mut TestAppContext) {
    let (h, page, store) = open_table(cx);
    act(cx, h, |w, cx| w.right_click("table-row-t_0003", cx));
    act(cx, h, |w, cx| w.press("d", cx));
    elsewhere(cx, &page, |d| {
        d.nodes.push(node("t_0004", Some("t_0003"), "新子任务"));
    });
    act(cx, h, |w, cx| w.press("tab", cx));
    act(cx, h, |w, cx| w.press("enter", cx));
    assert!(calls(cx, &store, "task.delete").is_empty());
    assert!(notice(cx, &page).is_some_and(|n| n.contains("没有动「前端」")));
}

#[gpui_kit::test]
fn a_task_added_to_a_running_plan_starts_when_the_person_says_so(cx: &mut TestAppContext) {
    let (h, page, store) = open_table(cx);
    elsewhere(cx, &page, |d| {
        d.nodes[0].phase = "approved".into();
        d.nodes[1].phase = "approved".into();
    });
    act(cx, h, |w, cx| w.click("table-add", cx));
    act(cx, h, |w, cx| {
        w.input("写文档", cx);
        w.press("enter", cx);
    });
    assert_eq!(calls(cx, &store, "task.create")[0].params["phase"], "draft");
    // 前端 is such a draft: its row menu starts it.
    act(cx, h, |w, cx| w.right_click("table-row-t_0003", cx));
    act(cx, h, |w, cx| w.press("g", cx));
    let go = calls(cx, &store, "plan.approve");
    assert_eq!(go.len(), 1, "{go:?}");
    assert_eq!(go[0].params["id"], "t_0003");
}

/// Answers a split's calls; `refused` is the one method the daemon says no to.
fn refuse(cx: &mut TestAppContext, store: &Entity<Store>, refused: &'static [&'static str]) {
    use captain_protocol::{CaptainError, ErrorCode};
    cx.update(|cx| {
        store.update(cx, |s, _| {
            s.answer_with(move |m, _| {
                if refused.contains(&m) {
                    Err(CaptainError::new(ErrorCode::Conflict, "stale"))
                } else if m == "task.create" {
                    Ok(serde_json::json!({"task": {"id": "t_00ff"}}))
                } else {
                    Ok(serde_json::json!({}))
                }
            });
        });
    });
}

#[gpui_kit::test]
fn a_split_refused_halfway_takes_its_new_task_away(cx: &mut TestAppContext) {
    let (h, page, store) = open_table(cx);
    open_rows(cx, h);
    refuse(cx, &store, &["task.update"]);
    act(cx, h, |w, cx| w.click("table-split-t_0002-1", cx));
    assert_eq!(
        methods(cx, &store),
        ["task.create", "task.update", "task.delete"]
    );
    let del = calls(cx, &store, "task.delete");
    assert!(del[0].params["id"] == "t_00ff" && del[0].confirmed);
    assert!(notice(cx, &page).is_some_and(|n| n.starts_with("没有拆")));
    // It can't be taken away either: the notice says what is left.
    refuse(cx, &store, &["task.update", "task.delete"]);
    act(cx, h, |w, cx| w.click("table-split-t_0002-1", cx));
    assert!(notice(cx, &page).is_some_and(|n| n.contains("重复的验收条")));
}

#[gpui_kit::test]
fn a_split_carries_the_waits_it_can(cx: &mut TestAppContext) {
    let (h, page, store) = open_table(cx);
    open_rows(cx, h);
    elsewhere(cx, &page, |d| {
        d.nodes.push(node("t_0004", Some("t_0001"), "文档"));
        for id in ["t_0003", "t_0004"] {
            d.deps.push(super::data::Dep {
                blocker_id: "t_0002".into(),
                blocked_id: id.into(),
            });
        }
    });
    refuse(cx, &store, &["task.addDep"]);
    act(cx, h, |w, cx| w.click("table-split-t_0002-1", cx));
    assert_eq!(calls(cx, &store, "task.addDep").len(), 2);
    assert!(calls(cx, &store, "task.delete").is_empty());
    assert!(notice(cx, &page).is_some_and(|n| n.contains("等待关系没接到")));
}

/// Switching the language builds the page again, and so does the next start: a half-edited cell
/// went with the old one (12/22).
#[gpui_kit::test]
fn a_half_edited_cell_survives_a_restart(cx: &mut TestAppContext) {
    let home = tempfile::tempdir().unwrap();
    cx.update(|cx| crate::ui::draft::install(home.path(), cx));
    let (h, _, store) = open_table(cx);
    open_rows(cx, h);
    let again = |cx: &mut TestAppContext, acceptance: &str| {
        // Forgets what is in memory and reads the file.
        cx.update(|cx| crate::ui::draft::install(home.path(), cx));
        let page = h
            .update(cx, |root, window, cx| {
                let view = cx.new(|cx| PlanPage::new("t_0001", window, cx));
                *root = Root::new(view.clone(), window, cx);
                view
            })
            .unwrap();
        cx.run_until_parked();
        let mut d = plan();
        d.nodes[1].acceptance = acceptance.into();
        d.nodes.push(node("t_0003", Some("t_0001"), "前端"));
        cx.update(|cx| page.update(cx, |p, cx| p.show(d, cx)));
        cx.run_until_parked();
        open_rows(cx, h);
    };
    act(cx, h, |w, cx| w.click("table-title-t_0003", cx));
    act(cx, h, |w, cx| w.input("网页", cx));
    again(cx, "- 返回 200\n- 有测试");
    act(cx, h, |w, cx| {
        assert_eq!(w.find("table-editor").value(), Some("网页"));
        w.click("table-editor", cx);
        w.press("enter", cx);
    });
    let sent = calls(cx, &store, "task.update");
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(sent[0].params["id"], "t_0003");
    assert_eq!(sent[0].params["patch"]["title"], "网页");
    // A line whose place another one took meanwhile is added, not written over that one.
    act(cx, h, |w, cx| w.click("table-line-t_0002-1", cx));
    act(cx, h, |w, cx| w.input("有三条测试", cx));
    again(cx, "- 返回 200\n- 有日志");
    act(cx, h, |w, cx| w.click("table-editor", cx));
    act(cx, h, |w, cx| w.press("enter", cx));
    let sent = calls(cx, &store, "task.update");
    let lines = sent[1].params["patch"]["acceptance"].as_str().unwrap();
    assert!(
        lines.contains("有日志") && lines.contains("有三条测试"),
        "{lines}"
    );
    // Dropped with Esc: it does not come back.
    act(cx, h, |w, cx| w.click("table-title-t_0003", cx));
    act(cx, h, |w, cx| w.input("不要了", cx));
    act(cx, h, |w, cx| w.press("escape", cx));
    again(cx, "- 返回 200");
    act(cx, h, |w, _| assert!(w.try_find("table-editor").is_none()));
}

#[gpui_kit::test]
fn a_row_says_what_it_does_and_keeps_the_rest_behind_its_arrow(cx: &mut TestAppContext) {
    let (h, page, _) = open(cx);
    let mut d = plan();
    d.nodes[1].brief =
        "接口改成先查缓存。\n\n缓存十分钟。\n\n## For the agent\n\n用 `cache.rs`。".into();
    cx.update(|cx| page.update(cx, |p, cx| p.show(d, cx)));
    cx.run_until_parked();
    let shown = |cx: &mut TestAppContext| {
        cx.update_window(h.into(), |_, w, cx| {
            w.render_frame(cx);
            [
                "table-says-t_0002",
                "table-size-t_0002",
                "table-model-t_0002",
            ]
            .map(|id| w.try_find(id).is_some())
        })
        .unwrap()
    };
    assert_eq!(shown(cx), [true, false, false]);
    act(cx, h, |w, cx| w.click("table-says-t_0002", cx));
    // Opened, the brief stands there instead of its first words, less what only its agent needs.
    assert_eq!(shown(cx), [false, true, true]);
    cx.update_window(h.into(), |_, w, _| {
        let texts = gpui_kit::base::test_support::texts(w);
        let says = |what: &str| texts.iter().any(|t| t.text().contains(what));
        assert!(says("缓存十分钟") && !says("cache.rs") && !says("For the agent"));
    })
    .unwrap();
}

/// Luke 12/24: how the tasks depend on each other.
#[gpui_kit::test]
fn a_click_in_the_picture_goes_to_the_tasks_row(cx: &mut TestAppContext) {
    let (h, page, _) = open_table(cx);
    // Nothing waits, so there is nothing to draw.
    act(cx, h, |w, _| {
        assert!(w.try_find("plan-map-t_0003").is_none());
    });
    elsewhere(cx, &page, |d| {
        for i in 4..30 {
            d.nodes
                .push(node(&format!("t_{i:04}"), Some("t_0001"), "更多"));
        }
        d.deps.push(super::data::Dep {
            blocker_id: "t_0002".into(),
            blocked_id: "t_0020".into(),
        });
    });
    act(cx, h, |w, cx| w.click("plan-map-t_0020", cx));
    // The page does this on the frame after; the test window has no frames of its own.
    act(cx, h, |_, _| ());
    assert!(cx.update(|cx| page.update(cx, |p, cx| p.go_to_task("t_0020", cx))));
    let shaded = cx.update(|cx| page.read(cx).table.read(cx).menu_row.clone());
    assert_eq!(shaded.as_deref(), Some("t_0020"));
    act(cx, h, |w, _| {
        let bar = w.find("plan-doc").bounds();
        let row = w.find("table-row-t_0020").bounds();
        assert!(row.top() >= bar.top() && row.bottom() <= bar.bottom());
    });
}

/// Luke 12/25: only what matters is checked by itself, and one switch checks every task.
#[gpui_kit::test]
fn a_task_and_the_whole_plan_can_ask_for_checks(cx: &mut TestAppContext) {
    let (h, _, store) = open_table(cx);
    open_rows(cx, h);
    act(cx, h, |w, cx| w.click("table-check-t_0003", cx));
    act(cx, h, |w, cx| w.click("table-check-all", cx));
    let up = calls(cx, &store, "task.update");
    let sent: Vec<_> = up
        .iter()
        .map(|c| (c.params["id"].as_str().unwrap(), &c.params["patch"]))
        .collect();
    let (own, all) = (
        serde_json::json!({"verify": "own"}),
        serde_json::json!({"verify": "all"}),
    );
    assert_eq!(sent, [("t_0003", &own), ("t_0001", &all)]);
}
