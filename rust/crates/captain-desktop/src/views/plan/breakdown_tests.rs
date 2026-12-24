use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AppContext as _, TestAppContext, base::Root};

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

/// A language switch builds every page again, and the frame drops all but the last eight.
#[gpui_kit::test]
fn picks_survive_the_page_being_built_again(cx: &mut TestAppContext) {
    let (h, page, store) = open(cx);
    let mut d = plan();
    d.reviews = vec![ReviewAsk {
        id: "a_1".into(),
        body: "看看\nSend it back to Captain".into(),
        ..ReviewAsk::default()
    }];
    cx.update(|cx| page.update(cx, |p, cx| p.show(d.clone(), cx)));
    cx.run_until_parked();
    act(cx, h, |w, cx| w.click("table-fold-t_0002", cx));
    act(cx, h, |w, cx| w.click("table-down-t_0002", cx));
    let again = |cx: &mut TestAppContext, d: &PlanData| {
        let view = h
            .update(cx, |root, window, cx| {
                let view = cx.new(|cx| PlanPage::new("t_0001", window, cx));
                *root = Root::new(view.clone(), window, cx);
                view
            })
            .unwrap();
        cx.update(|cx| view.update(cx, |p, cx| p.show(d.clone(), cx)));
        cx.run_until_parked();
        view
    };
    again(cx, &d);
    act(cx, h, |w, _| assert!(w.try_find("plan-approve").is_none()));
    act(cx, h, |w, cx| w.click("plan-hand-over", cx));
    assert_eq!(calls(cx, &store, "ask.answer").len(), 1);

    // The page was gone when the plan came back: what was handed over is not picked again.
    d.reviews[0].id = "a_2".into();
    let view = again(cx, &d);
    assert_eq!(cx.update(|cx| view.read(cx).changes()), 0);
    let view = again(cx, &d);
    assert_eq!(cx.update(|cx| view.read(cx).changes()), 0);
}
