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

fn open_at(
    width: f32,
    height: f32,
    cx: &mut TestAppContext,
) -> (WindowHandle<Root>, Entity<PlanPage>) {
    cx.update(gpui_kit::init);
    cx.update(|cx| nav::install(|_| shop::store(), cx));
    let mut page = None;
    let handle = cx.open_window(
        size(px(width), px(height)),
        |window, cx: &mut Context<Root>| {
            let view = cx.new(|cx| PlanPage::new(ROOT, window, cx));
            page = Some(view.clone());
            Root::new(view, window, cx)
        },
    );
    cx.run_until_parked();
    (handle, page.expect("the window ran its builder"))
}

fn open(width: f32, cx: &mut TestAppContext) -> (WindowHandle<Root>, Entity<PlanPage>) {
    open_at(width, 2400., cx)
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
    // The list keeps the order of the plan, whatever part shows: 1.2 before 3.2.
    let order: Vec<_> = cx.update(|cx| page.read(cx).talk.iter().map(|c| c.id.clone()).collect());
    let ends: Vec<_> = order.iter().filter_map(|id| id.chars().last()).collect();
    assert_eq!(ends, ['3', '1', '2']);
    click(handle, &format!("plan-card-{}", order[2]), cx);
    assert!(there(handle, &row("32"), cx) && !there(handle, &row("23"), cx));
    click(handle, &format!("plan-card-{}", order[1]), cx);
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
fn the_page_goes_with_the_task_on_it(cx: &mut TestAppContext) {
    let (handle, page) = open(1400., cx);
    let (part, other) = (shop::id("30"), shop::id("10"));
    let show = |d: &super::data::PlanData, cx: &mut TestAppContext| {
        cx.update(|cx| page.update(cx, |p, cx| p.show(d.clone(), cx)));
        cx.run_until_parked();
        cx.update(|cx| page.read(cx).section())
    };
    let whole = cx.update(|cx| page.read(cx).data.clone());
    // Its last subtask gone, or new ones in it: it stays the part it was.
    click(handle, &format!("plan-go-{part}"), cx);
    let mut bare = whole.clone();
    bare.nodes.retain(|n| n.parent_id.as_ref() != Some(&part));
    for d in [&bare, &whole] {
        assert_eq!(show(d, cx), Some(Section::Part(part.clone())));
    }
    // Moved under another part, it shows there.
    let mut moved = whole.clone();
    for n in moved.nodes.iter_mut().filter(|n| n.id == part) {
        n.parent_id = Some(other.clone());
    }
    assert_eq!(show(&moved, cx), Some(Section::Part(other)));

    // A plan of one level is one page. The person's first subtask divides it; an agent's does not
    // take the person anywhere.
    let mut flat = whole.clone();
    flat.nodes
        .retain(|n| n.parent_id.is_none() || n.parent_id.as_ref() == Some(&whole.root_id));
    for (split, to) in [
        (None, Section::Overview),
        (Some(part.clone()), Section::Part(part.clone())),
    ] {
        cx.update(|cx| page.update(cx, |p, _| p.chosen = Section::Overview));
        assert_eq!(show(&flat, cx), None);
        cx.update(|cx| page.update(cx, |p, _| p.split = split));
        assert_eq!(show(&whole, cx), Some(to));
    }
}

#[gpui_kit::test]
fn a_narrow_page_names_only_the_parts(cx: &mut TestAppContext) {
    let (handle, _) = open(700., cx);
    assert!(there(handle, &format!("plan-go-{}", shop::id("10")), cx));
    assert!(!there(handle, &format!("plan-go-{}", shop::id("11")), cx));
}

#[gpui_kit::test]
fn a_part_starts_at_its_top(cx: &mut TestAppContext) {
    let (handle, page) = open_at(1600., 1050., cx);
    click(handle, &format!("plan-go-{}", shop::id("10")), cx);
    for _ in 0..3 {
        assert!(there(handle, &row("10"), cx));
        let gap = cx
            .update_window(handle.into(), |_, window, cx| {
                window.render_frame(cx);
                let head = gpui_kit::SharedString::from(row("10"));
                window.find(head).bounds().top() - window.find("plan-doc").bounds().top()
            })
            .unwrap();
        assert_eq!(gap, px(20.));
        let top = cx.update(|cx| page.read(cx).doc.list.logical_scroll_top());
        assert_eq!((top.item_ix, top.offset_in_item), (0, px(0.)));
    }
}

/// A part with no tasks of its own is one task: all of it shows, and nothing splits it by accident.
#[gpui_kit::test]
fn a_part_of_one_task_shows_all_of_it(cx: &mut TestAppContext) {
    let (handle, page) = open(1400., cx);
    let mut d = cx.update(|cx| page.read(cx).data.clone());
    let (part, up) = (shop::id("30"), Some(shop::id("30")));
    d.nodes.retain(|n| n.parent_id != up);
    cx.update(|cx| page.update(cx, |p, cx| p.show(d, cx)));
    cx.run_until_parked();
    click(handle, &format!("plan-go-{part}"), cx);
    assert!(there(handle, &row("30"), cx));
    assert!(there(handle, &format!("table-addline-{part}"), cx));
    assert!(there(handle, &format!("table-down-{part}"), cx));
    assert!(!there(handle, "table-add", cx));
    assert!(!there(handle, &row("21"), cx));
}
