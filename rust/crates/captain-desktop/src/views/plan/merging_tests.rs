//! A merge from the row menu against a daemon whose tree changes meanwhile (P2, 12/22).
#![allow(clippy::expect_used, clippy::unwrap_used)]

use std::cell::RefCell;
use std::rc::Rc;

use captain_protocol::Api;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AppContext as _, Entity, TestAppContext, WindowHandle, base::Root};
use serde_json::{Value, json};

use super::page::PlanPage;
use super::page_tests::{calls, open_at, plan};
use crate::store::Store;

const ROOT: &str = "t_00000000000000000000000000000001";
const KEEP: &str = "t_00000000000000000000000000000002";
const GONE: &str = "t_00000000000000000000000000000003";
const NEW: &str = "t_00000000000000000000000000000004";

type Tree = Rc<RefCell<Vec<Value>>>;

fn task(id: &str, parent: Option<&str>, title: &str, acceptance: &str) -> Value {
    let at = "2026-12-22T00:00:00Z";
    json!({
        "id": id, "parentId": parent, "ord": 0, "title": title, "brief": "b",
        "acceptance": acceptance, "phase": "draft", "intent": "todo", "archivedAt": null,
        "model": null, "effort": null, "size": null, "leaderRunId": null, "pickedRunId": null,
        "repo": null, "isOption": false, "noRepo": true, "version": 3, "createdAt": at,
        "updatedAt": at, "displayState": "draft", "ready": false, "wave": null,
        "onCriticalPath": false, "currentRunId": null, "childCount": 0, "verdict": null,
        "badges": {"total": 0, "done": 0, "running": 0, "failed": 0, "asksForUser": 0,
                   "costUsd": 0, "costIsEstimate": false, "ownCostUsd": 0},
    })
}

/// The daemon's side of the calls a merge makes. `after_update` runs once the first step is in, as
/// an edit from elsewhere that lands in the middle would.
fn daemon(tree: &Tree, method: &str, p: &Value, after_update: &dyn Fn(&Tree)) -> Value {
    match method {
        "task.tree" => {
            let v = json!({"nodes": *tree.borrow(), "deps": []});
            Api::get().unwrap().check_result(method, &v).unwrap();
            return v;
        }
        "task.update" => {
            for n in tree.borrow_mut().iter_mut().filter(|n| n["id"] == p["id"]) {
                for (k, v) in p["patch"].as_object().unwrap() {
                    n[k] = v.clone();
                }
            }
            after_update(tree);
        }
        "task.move" => {
            for n in tree.borrow_mut().iter_mut().filter(|n| n["id"] == p["id"]) {
                n["parentId"] = p["newParentId"].clone();
            }
        }
        "task.delete" => tree
            .borrow_mut()
            .retain(|n| n["id"] != p["id"] && n["parentId"] != p["id"]),
        _ => {}
    }
    json!({})
}

struct Setup {
    handle: WindowHandle<Root>,
    page: Entity<PlanPage>,
    store: Entity<Store>,
    tree: Tree,
}

/// 甲 and 乙 under the root, and 甲's menu asking whether to merge 乙 into it.
fn asking(cx: &mut TestAppContext, after_update: impl Fn(&Tree) + 'static) -> Setup {
    let (handle, page, store): (_, _, Entity<Store>) = open_at(ROOT, cx);
    let tree: Tree = Rc::new(RefCell::new(vec![
        task(ROOT, None, "根", ""),
        task(KEEP, Some(ROOT), "甲", "- a1"),
        task(GONE, Some(ROOT), "乙", "- b1"),
    ]));
    let answers = Rc::clone(&tree);
    cx.update(|cx| {
        store.update(cx, |s, _| {
            s.answer_with(move |m, p| Ok(daemon(&answers, m, p, &after_update)));
        });
        page.update(cx, |p, cx| {
            let mut d = plan();
            d.root_id = ROOT.into();
            d.nodes = serde_json::from_value(json!(*tree.borrow())).unwrap();
            p.show(d, cx);
        });
    });
    cx.run_until_parked();
    press(cx, handle, None);
    press(cx, handle, Some("m"));
    assert!(calls(cx, &store, "task.update").is_empty(), "asks first");
    Setup {
        handle,
        page,
        store,
        tree,
    }
}

/// Opens 甲's menu, or presses `key` in it.
fn press(cx: &mut TestAppContext, h: WindowHandle<Root>, key: Option<&str>) {
    cx.update_window(h.into(), |_, w, cx| {
        w.render_frame(cx);
        match key {
            None => w.right_click("table-row-t_00000000000000000000000000000002", cx),
            Some(k) => w.press(k, cx),
        }
    })
    .unwrap();
    cx.run_until_parked();
}

fn field(tree: &Tree, id: &str, key: &str) -> Option<String> {
    let t = tree.borrow();
    let n = t.iter().find(|n| n["id"] == id)?;
    n[key].as_str().map(str::to_owned)
}

fn notice(cx: &mut TestAppContext, page: &Entity<PlanPage>) -> (String, bool) {
    cx.update(|cx| page.read(cx).notice.clone()).unwrap()
}

#[gpui_kit::test]
fn what_was_added_while_the_question_was_open_is_merged_too(cx: &mut TestAppContext) {
    let s = asking(cx, |_| {});
    s.tree.borrow_mut()[2]["acceptance"] = json!("- b1\n- 新加的");
    s.tree
        .borrow_mut()
        .push(task(NEW, Some(GONE), "新子任务", "- c1"));
    press(cx, s.handle, Some("tab"));
    press(cx, s.handle, Some("enter"));
    assert_eq!(
        field(&s.tree, KEEP, "acceptance").as_deref(),
        Some("- a1\n- b1\n- 新加的")
    );
    assert_eq!(field(&s.tree, NEW, "parentId").as_deref(), Some(KEEP));
    assert_eq!(field(&s.tree, GONE, "title"), None);
    let del = calls(cx, &s.store, "task.delete");
    assert!(del.len() == 1 && del[0].confirmed, "{del:?}");
    assert!(!notice(cx, &s.page).1);
}

#[gpui_kit::test]
fn what_is_added_during_the_merge_stops_the_delete(cx: &mut TestAppContext) {
    let s = asking(cx, |t| {
        t.borrow_mut()[2]["acceptance"] = json!("- b1\n- 新加的");
    });
    press(cx, s.handle, Some("tab"));
    press(cx, s.handle, Some("enter"));
    assert_eq!(
        field(&s.tree, GONE, "acceptance").as_deref(),
        Some("- b1\n- 新加的")
    );
    let (text, bad) = notice(cx, &s.page);
    assert!(bad && text.contains("「乙」没有删"), "{text}");
    // Merging once more finishes it, without a second "b1".
    press(cx, s.handle, None);
    press(cx, s.handle, Some("m"));
    press(cx, s.handle, Some("tab"));
    press(cx, s.handle, Some("enter"));
    assert_eq!(field(&s.tree, GONE, "title"), None);
    assert_eq!(
        field(&s.tree, KEEP, "acceptance").as_deref(),
        Some("- a1\n- b1\n- 新加的")
    );
}
