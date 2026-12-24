//! A plan of several parts, one part at a time, over the demo's plan of three layers.
#![allow(clippy::expect_used, clippy::unwrap_used)]

use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{
    AppContext as _, Context, Entity, TestAppContext, WindowHandle, base::Root, px, size,
};

use super::document::Row;
use super::page::PlanPage;
use super::sections::Section;
use crate::app::nav;
use crate::demo::{plan::ROOT, shop};

fn open(width: f32, cx: &mut TestAppContext) -> (WindowHandle<Root>, Entity<PlanPage>) {
    cx.update(gpui_kit::init);
    cx.update(|cx| nav::install(|_| shop::store(), cx));
    let mut page = None;
    let handle = cx.open_window(
        size(px(width), px(2400.)),
        |window, cx: &mut Context<Root>| {
            let view = cx.new(|cx| PlanPage::new(ROOT, window, cx));
            page = Some(view.clone());
            Root::new(view, window, cx)
        },
    );
    cx.run_until_parked();
    (handle, page.expect("the window ran its builder"))
}

fn there(handle: WindowHandle<Root>, id: &str, cx: &mut TestAppContext) -> bool {
    let id = gpui_kit::ElementId::from(gpui_kit::SharedString::from(id.to_owned()));
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        window.try_find(id).is_some()
    })
    .unwrap()
}

fn click(handle: WindowHandle<Root>, id: &str, cx: &mut TestAppContext) {
    let id = gpui_kit::ElementId::from(gpui_kit::SharedString::from(id.to_owned()));
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click(id, cx);
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();
}

fn row(end: &str) -> String {
    format!("table-row-{}", shop::id(end))
}

#[gpui_kit::test]
fn a_part_shows_alone_with_its_tasks_and_its_decision(cx: &mut TestAppContext) {
    let (handle, page) = open(1400., cx);
    assert!(there(handle, "plan-goal", cx) && there(handle, "plan-after", cx));
    assert!(
        !there(handle, &row("11"), cx),
        "the tasks are in their parts"
    );
    assert!(!there(handle, "plan-decision-0", cx));

    click(handle, &format!("plan-go-{}", shop::id("10")), cx);
    cx.update(|cx| assert_eq!(page.read(cx).section(), Some(Section::Part(shop::id("10")))));
    for shown in ["10", "11", "12", "13"] {
        assert!(there(handle, &row(shown), cx), "{shown}");
    }
    assert!(there(handle, "plan-decision-0", cx) && there(handle, "plan-part-waited-for", cx));
    for gone in ["plan-goal", "plan-decision-1", "plan-risk-0", &row("21")] {
        assert!(!there(handle, gone, cx), "{gone}");
    }
}

#[gpui_kit::test]
fn a_task_a_decision_and_a_comment_bring_up_their_part(cx: &mut TestAppContext) {
    let (handle, page) = open(1400., cx);
    click(handle, &format!("plan-go-{}", shop::id("23")), cx);
    assert!(there(handle, &row("23"), cx) && !there(handle, &row("12"), cx));
    // The only comment is on a task of the first part.
    click(handle, "plan-next-comment", cx);
    assert!(there(handle, &row("12"), cx) && !there(handle, &row("23"), cx));
    cx.update_window(handle.into(), |_, window, cx| window.press("escape", cx))
        .unwrap();
    click(handle, "plan-go-decision-1", cx);
    assert!(there(handle, "plan-decision-1", cx) && !there(handle, "plan-decision-0", cx));
    click(handle, "plan-go-overview", cx);
    cx.update(|cx| {
        let p = page.read(cx);
        assert_eq!(p.doc.rows[..3], [Row::Goal, Row::Opening, Row::TasksHead]);
    });
}

#[gpui_kit::test]
fn a_part_that_is_gone_leaves_the_overview(cx: &mut TestAppContext) {
    let (handle, page) = open(1400., cx);
    click(handle, &format!("plan-go-{}", shop::id("30")), cx);
    let mut d = cx.update(|cx| page.read(cx).data.clone());
    let gone = shop::id("30");
    d.nodes
        .retain(|n| n.id != gone && n.parent_id.as_ref() != Some(&gone));
    cx.update(|cx| page.update(cx, |p, cx| p.show(d, cx)));
    cx.run_until_parked();
    assert!(there(handle, "plan-goal", cx));
}

#[gpui_kit::test]
fn a_narrow_page_names_only_the_parts(cx: &mut TestAppContext) {
    let (handle, _) = open(700., cx);
    assert!(there(handle, &format!("plan-go-{}", shop::id("10")), cx));
    assert!(!there(handle, &format!("plan-go-{}", shop::id("11")), cx));
}
