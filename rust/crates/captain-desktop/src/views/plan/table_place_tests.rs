//! Where things stand on a plan in parts while its table is edited: nothing the person is about to
//! click may move (exploratory test 12/23).
#![allow(clippy::expect_used, clippy::unwrap_used)]

use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{
    AppContext as _, Entity, Pixels, ScrollDelta, TestAppContext, WindowHandle, base::Root, point,
    px,
};

use super::data::fixtures::node;
use super::data::{Comment, Field, Thread};
use super::page::PlanPage;
use super::page_tests::calls;
use super::parts_view_tests::open_demo;
use super::table_tests::act;
use crate::demo::plan::ROOT;

const LAST: &str = "t_00000000000000000000000000000004";
const LAST_ROW: &str = "table-row-t_00000000000000000000000000000004";
const LAST_TALK: &str = "table-talk-t_00000000000000000000000000000004";

fn top(cx: &mut TestAppContext, h: WindowHandle<Root>, id: &'static str) -> Pixels {
    cx.update_window(h.into(), |_, w, cx| {
        w.render_frame(cx);
        w.find(id).bounds().top()
    })
    .unwrap()
}

fn scroll(cx: &mut TestAppContext, h: WindowHandle<Root>, by: f32) {
    act(cx, h, |w, cx| {
        w.scroll("plan-doc", ScrollDelta::Pixels(point(px(0.), px(by))), cx);
    });
}

/// `n` more tasks under the root, as the next read brings them.
fn grow(cx: &mut TestAppContext, page: &Entity<PlanPage>, n: usize) {
    cx.update(|cx| {
        page.update(cx, |p, cx| {
            let mut d = p.data.clone();
            for _ in 0..n {
                let id = format!("t_1{:031}", d.nodes.len());
                d.nodes.push(node(&id, Some(ROOT), "又一个"));
            }
            p.show(d, cx);
        });
    });
    cx.run_until_parked();
}

fn talk_on_last(cx: &mut TestAppContext, page: &Entity<PlanPage>) {
    let thread = |id: &str, body: &str| Thread {
        id: id.into(),
        task_id: LAST.into(),
        field: Field::Node,
        state: "open".into(),
        comments: vec![Comment {
            id: format!("c_{id}"),
            author: "user".into(),
            body: body.into(),
            ..Comment::default()
        }],
        quote: String::new(),
        anchor: None,
        label: None,
    };
    cx.update(|cx| {
        page.update(cx, |p, cx| {
            let mut d = p.data.clone();
            d.threads = vec![thread("th_1", "旧的"), thread("th_2", "新的")];
            p.show(d, cx);
        });
    });
    cx.run_until_parked();
}

#[gpui_kit::test]
fn what_an_edit_did_is_said_without_moving_the_table(cx: &mut TestAppContext) {
    let (h, page, _) = open_demo(1200., 2400., cx);
    let before = top(cx, h, LAST_ROW);
    cx.update(|cx| page.update(cx, |p, cx| p.say(("已移动「一」".into(), false), cx)));
    act(cx, h, |w, _| assert!(w.find("plan-notice").visible()));
    assert_eq!(top(cx, h, LAST_ROW), before);
}

#[gpui_kit::test]
fn a_scrolled_table_stays_put_when_tasks_come(cx: &mut TestAppContext) {
    let (h, page, _) = open_demo(1200., 500., cx);
    grow(cx, &page, 8);
    act(cx, h, |w, cx| w.click("plan-page", cx));
    cx.update(|cx| page.update(cx, |p, _| p.doc.reveal_tasks()));
    cx.run_until_parked();
    act(cx, h, |_, _| ());
    scroll(cx, h, -150.);
    let before = top(cx, h, LAST_ROW);
    grow(cx, &page, 3);
    assert_eq!(top(cx, h, LAST_ROW), before);
}

#[gpui_kit::test]
fn the_box_that_adds_tasks_stays_in_the_window(cx: &mut TestAppContext) {
    let (h, page, _) = open_demo(1200., 500., cx);
    cx.update(|cx| page.update(cx, |p, _| p.doc.reveal_tasks()));
    act(cx, h, |_, _| ());
    scroll(cx, h, -200.);
    act(cx, h, |w, cx| w.click("table-add", cx));
    grow(cx, &page, 6);
    act(cx, h, |w, _| {
        assert!(w.find("table-add").bounds().top() > px(500.), "pushed out");
    });
    // The page does this on the frame after; the test window has no frames of its own.
    cx.update(|cx| page.update(cx, |p, cx| p.reveal_add(cx)));
    act(cx, h, |w, _| {
        let b = w.find("table-add").bounds();
        assert!(b.bottom() <= px(500.) && b.top() > px(0.), "{b:?}");
    });
}

#[gpui_kit::test]
fn the_count_of_comments_opens_the_newest_one(cx: &mut TestAppContext) {
    let (h, page, store) = open_demo(1200., 2400., cx);
    talk_on_last(cx, &page);
    let before = top(cx, h, LAST_ROW);
    act(cx, h, |w, cx| w.click(LAST_TALK, cx));
    assert_eq!(top(cx, h, LAST_ROW), before);
    act(cx, h, |w, cx| {
        w.input("再想想", cx);
        w.press("enter", cx);
    });
    let sent = calls(cx, &store, "comment.reply");
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(sent[0].params["threadId"], "th_2");
}

#[gpui_kit::test]
fn escape_closes_the_box_for_a_task(cx: &mut TestAppContext) {
    let (h, page, _) = open_demo(1200., 2400., cx);
    cx.update(|cx| {
        page.update(cx, |p, cx| {
            let mut d = p.data.clone();
            d.threads.clear();
            p.show(d, cx);
        });
    });
    act(cx, h, |w, cx| w.click(LAST_TALK, cx));
    act(cx, h, |w, cx| {
        // Beside the row that was clicked, not at the top of the page (12/23).
        let (pop, row) = (w.find("plan-pop").bounds(), w.find(LAST_TALK).bounds());
        let gap = pop.top() - row.bottom();
        assert!(gap > px(-20.) && gap < px(40.), "{pop:?} for {row:?}");
        w.press("escape", cx);
    });
    act(cx, h, |w, _| assert!(w.try_find("plan-pop").is_none()));
}
