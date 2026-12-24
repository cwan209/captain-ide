use gpui_kit::TestAppContext;
use gpui_kit::test::TestWindowExt as _;

use super::super::actions::tests::tree;
use super::super::data::ReviewAsk;
use super::super::page_tests::{calls, open, plan};
use super::super::table_tests::act;
use super::*;

#[test]
fn the_note_names_whole_tasks_only() {
    let mut d = tree();
    let ids = |s: &[&str]| -> Vec<String> { s.iter().map(|s| (*s).to_owned()).collect() };
    // t_0002 is a group already.
    let said = note(&d, &ids(&["t_0002", "t_0003", "t_gone"])).unwrap();
    assert!(said.ends_with("：\n- 1.1「接口」（t_0003）"), "{said}");
    assert_eq!(note(&d, &ids(&["t_0002"])), None);
    d.nodes[2].intent = "done".into();
    assert_eq!(note(&d, &ids(&["t_0003"])), None);
}

#[gpui_kit::test]
fn picked_tasks_go_to_the_writer_in_one_message(cx: &mut TestAppContext) {
    let (h, page, store) = open(cx);
    let mut d = plan();
    d.reviews = vec![ReviewAsk {
        id: "a_1".into(),
        body: "看看\nSend it back to Captain".into(),
        ..ReviewAsk::default()
    }];
    cx.update(|cx| page.update(cx, |p, cx| p.show(d, cx)));
    cx.run_until_parked();
    act(cx, h, |w, cx| w.click("table-fold-t_0002", cx));
    act(cx, h, |w, cx| w.click("table-down-t_0002", cx));
    act(cx, h, |w, _| assert!(w.try_find("plan-approve").is_none()));
    assert!(calls(cx, &store, "ask.answer").is_empty());
    // Taken back, there is nothing left to hand over.
    act(cx, h, |w, cx| w.click("table-down-t_0002", cx));
    act(cx, h, |w, _| assert!(w.try_find("plan-approve").is_some()));
    act(cx, h, |w, cx| w.click("table-down-t_0002", cx));
    act(cx, h, |w, cx| w.click("plan-hand-over", cx));
    let sent = calls(cx, &store, "ask.answer");
    assert_eq!(sent.len(), 1, "{sent:?}");
    let text = sent[0].params["text"].as_str().unwrap();
    assert!(text.contains("1「后端」（t_0002）"), "{text}");
}

#[gpui_kit::test]
fn with_no_review_open_the_leader_hears_at_once(cx: &mut TestAppContext) {
    let (h, page, store) = open(cx);
    let mut d = plan();
    d.reviews.clear();
    cx.update(|cx| page.update(cx, |p, cx| p.show(d, cx)));
    cx.run_until_parked();
    act(cx, h, |w, cx| w.click("table-fold-t_0002", cx));
    act(cx, h, |w, cx| w.click("table-down-t_0002", cx));
    let sent = calls(cx, &store, "comment.add");
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(sent[0].params["taskId"], "t_0002");
}
