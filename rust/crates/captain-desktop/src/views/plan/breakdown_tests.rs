#![allow(clippy::unwrap_used)]

use gpui_kit::TestAppContext;
use gpui_kit::test::TestWindowExt as _;

use super::super::data::{Comment, Field, ReviewAsk, Thread};
use super::super::page_tests::{calls, open, plan};
use super::super::table_tests::act;
use super::*;

/// The leader hears at once, also while the plan waits for the person, and only once.
#[gpui_kit::test]
fn a_task_to_break_down_goes_to_the_leader_at_once(cx: &mut TestAppContext) {
    let (h, page, store) = open(cx);
    let mut d = plan();
    d.reviews = vec![ReviewAsk {
        id: "a_1".into(),
        body: "看看\nSend it back to Quoll".into(),
        ..ReviewAsk::default()
    }];
    cx.update(|cx| page.update(cx, |p, cx| p.show(d.clone(), cx)));
    cx.run_until_parked();
    act(cx, h, |w, cx| w.click("table-fold-t_0002", cx));
    act(cx, h, |w, cx| w.click("table-down-t_0002", cx));
    let sent = calls(cx, &store, "comment.add");
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(sent[0].params["taskId"], "t_0002");
    assert!(calls(cx, &store, "ask.answer").is_empty());

    d.threads = vec![Thread {
        spot: None,
        id: "th_1".into(),
        task_id: "t_0002".into(),
        field: Field::Node,
        quote: String::new(),
        anchor: None,
        label: None,
        state: "open".into(),
        comments: vec![Comment {
            author: "user".into(),
            body: sent[0].params["body"].as_str().unwrap().into(),
            ..Comment::default()
        }],
    }];
    assert!(is_asked(&d, "t_0002"));
    assert_eq!(said(&d.threads[0].comments[0].body), "你按了「继续拆分」");
    assert_eq!(said("先做\n后端"), "你说「先做 后端」");
    cx.update(|cx| page.update(cx, |p, cx| p.show(d.clone(), cx)));
    cx.run_until_parked();
    act(cx, h, |w, cx| w.click("table-down-t_0002", cx));
    assert_eq!(calls(cx, &store, "comment.add").len(), 1);

    // The leader says why not; pressed again, the person wants it all the same.
    d.threads[0].comments.push(Comment {
        author: "agent:leader".into(),
        body: "一个 agent 十分钟能做完，拆开反而多一次检查。".into(),
        ..Comment::default()
    });
    assert!(!is_asked(&d, "t_0002"));
    cx.update(|cx| page.update(cx, |p, cx| p.show(d, cx)));
    cx.run_until_parked();
    act(cx, h, |w, cx| w.click("table-down-t_0002", cx));
    let sent = calls(cx, &store, "comment.add");
    assert_eq!(sent.len(), 2, "{sent:?}");
    assert_eq!(sent[1].params["body"], insist());
}
