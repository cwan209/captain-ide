//! The tree of tasks beside the plan, over the demo's plan of three layers.
#![allow(clippy::expect_used, clippy::unwrap_used)]

use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{
    AppContext as _, Bounds, ElementId, Entity, Pixels, SharedString, TestAppContext, WindowHandle,
    base::Root, point, px,
};

use super::page::PlanPage;
use super::sections::Section;
use super::split::{MIN, REST};
use super::toc_tests::{click, open, row, there};
use crate::demo::{plan::ROOT, shop};

fn place(handle: WindowHandle<Root>, id: &str, cx: &mut TestAppContext) -> Bounds<Pixels> {
    let id = ElementId::from(SharedString::from(id.to_owned()));
    // The width follows what the last paint measured.
    for _ in 0..3 {
        cx.update_window(handle.into(), |_, window, cx| window.render_frame(cx))
            .unwrap();
        cx.run_until_parked();
    }
    cx.update_window(handle.into(), |_, window, _| window.find(id).bounds())
        .unwrap()
}

fn chosen(page: &Entity<PlanPage>, cx: &mut TestAppContext) -> Option<String> {
    cx.update(|cx| {
        let tree = page.read(cx).tree(cx).expect("the plan has parts");
        tree.read(cx).chosen().map(str::to_owned)
    })
}

#[gpui_kit::test]
fn the_page_is_half_tree_and_half_plan(cx: &mut TestAppContext) {
    let (handle, _) = open(1400., cx);
    let tree = place(handle, "plan-tree", cx);
    assert!((tree.size.width - px(700.)).abs() < px(2.), "{tree:?}");
    let text = place(handle, "plan-doc", cx);
    assert!((text.left() - tree.right()).abs() < px(1.));
    // Neither goes below what it needs.
    let (handle, _) = open(800., cx);
    let tree = place(handle, "plan-tree", cx);
    assert!(
        (tree.size.width - px(800. - REST)).abs() < px(2.),
        "{tree:?}"
    );
}

#[gpui_kit::test]
fn the_line_between_them_drags(cx: &mut TestAppContext) {
    let (handle, _) = open(1400., cx);
    let drag = |to: f32, cx: &mut TestAppContext| {
        let line = place(handle, "plan-tree-edge", cx).center();
        cx.update_window(handle.into(), |_, window, cx| {
            window.drag(line, point(px(to), line.y), cx);
        })
        .unwrap();
        cx.run_until_parked();
        place(handle, "plan-tree", cx).size.width
    };
    assert!((drag(500., cx) - px(500.)).abs() < px(4.));
    assert!((drag(5., cx) - px(MIN)).abs() < px(1.));
    assert!((drag(1390., cx) - px(1400. - REST)).abs() < px(1.));
}

#[gpui_kit::test]
fn a_task_on_the_tree_and_the_plan_stay_together(cx: &mut TestAppContext) {
    let (handle, page) = open(1400., cx);
    let (part, task) = (shop::id("10"), shop::id("12"));
    // One of its tasks is a page like the part itself (Luke 12/25: "recursive"): it alone, all open.
    click(handle, &format!("node-{task}"), cx);
    assert!(there(handle, &row("12"), cx) && !there(handle, &row("11"), cx));
    assert!(there(handle, &format!("table-addline-{task}"), cx));
    assert_eq!(chosen(&page, cx), Some(task));
    // The way up is over it.
    click(handle, &format!("plan-up-{part}"), cx);
    assert!(there(handle, &row("12"), cx) && there(handle, &row("11"), cx));
    click(handle, &format!("node-{part}"), cx);
    cx.update(|cx| assert_eq!(page.read(cx).section(), Some(Section::Part(part.clone()))));
    assert_eq!(chosen(&page, cx), Some(part));
    // The plan goes somewhere by itself: the tree follows.
    cx.update(|cx| page.update(cx, |p, cx| p.choose(Section::Part(shop::id("30")), cx)));
    assert_eq!(chosen(&page, cx), Some(shop::id("30")));
    click(handle, &format!("node-{ROOT}"), cx);
    cx.update(|cx| assert_eq!(page.read(cx).section(), Some(Section::Overview)));
}

#[gpui_kit::test]
fn the_tasks_can_be_a_list_with_the_same_tasks_open_and_chosen(cx: &mut TestAppContext) {
    let (handle, page) = open(1400., cx);
    let (part, task) = (shop::id("10"), shop::id("12"));
    click(handle, "tree-as-list", cx);
    // What a task waits for is there by number, so that the title has the room.
    let says = |id: &str, cx: &mut TestAppContext| {
        let id = ElementId::from(SharedString::from(format!("tree-says-{id}")));
        cx.update_window(handle.into(), |_, window, cx| {
            window.render_frame(cx);
            window
                .try_find(id)
                .and_then(|e| e.label().map(str::to_owned))
        })
        .unwrap()
    };
    assert_eq!(says(&task, cx).as_deref(), Some("等 1.1"));
    assert_eq!(says(&shop::id("11"), cx), None);
    assert!(place(handle, "plan-tree", cx).size.width < px(400.));
    assert!(there(handle, "tree-list", cx) && !there(handle, "tree-canvas", cx));
    // Each level further in, and the plan follows a row as it does a card.
    let left = |id: &str, cx: &mut TestAppContext| place(handle, id, cx).left();
    let (outer, inner) = (format!("shut-{part}"), format!("node-{task}"));
    assert!(left(&outer, cx) > left(&format!("node-{part}"), cx));
    click(handle, &inner, cx);
    assert!(there(handle, &row("12"), cx) && !there(handle, &row("11"), cx));
    assert_eq!(chosen(&page, cx), Some(task.clone()));
    // Shut, by the arrow and by the keys; choosing the part does not open it.
    click(handle, &outer, cx);
    assert!(!there(handle, &inner, cx));
    click(handle, &format!("node-{part}"), cx);
    assert!(!there(handle, &inner, cx) && there(handle, &row("12"), cx));
    let press = |key: &str, cx: &mut TestAppContext| {
        cx.update_window(handle.into(), |_, window, cx| window.press(key, cx))
            .unwrap();
        cx.run_until_parked();
    };
    press("right", cx);
    assert!(there(handle, &inner, cx));
    press("down", cx);
    assert_eq!(chosen(&page, cx), Some(shop::id("11")));
    press("left", cx);
    assert_eq!(chosen(&page, cx), Some(part.clone()));
    // Back: what is chosen stays chosen.
    click(handle, "tree-as-picture", cx);
    assert!(there(handle, "tree-canvas", cx) && there(handle, &format!("node-{part}"), cx));
    assert_eq!(chosen(&page, cx), Some(part));
}

/// Laid over the text, the comments hid the words they are about.
#[gpui_kit::test]
fn open_comments_stand_beside_the_text_and_the_tree_makes_room(cx: &mut TestAppContext) {
    let (handle, _) = open(1180., cx);
    let (tree, text) = (
        place(handle, "plan-tree", cx),
        place(handle, "plan-doc", cx),
    );
    click(handle, "plan-list-open", cx);
    let list = place(handle, "plan-column", cx);
    let narrower = place(handle, "plan-tree", cx);
    let now = place(handle, "plan-doc", cx);
    assert!(now.right() <= list.left() + px(1.), "{now:?} {list:?}");
    assert!((now.size.width - text.size.width).abs() < px(2.));
    assert!(narrower.size.width < tree.size.width);
    click(handle, "plan-list-shut", cx);
    assert_eq!(place(handle, "plan-tree", cx).size.width, tree.size.width);
}

#[gpui_kit::test]
fn the_subtasks_of_the_chosen_task_show_whole(cx: &mut TestAppContext) {
    let (handle, _) = open(1100., cx);
    click(handle, &format!("node-{}", shop::id("10")), cx);
    let tree = place(handle, "plan-tree", cx);
    for id in ["10", "11", "12", "13"] {
        let card = place(handle, &format!("node-{}", shop::id(id)), cx);
        assert!(
            card.left() >= tree.left() && card.right() <= tree.right(),
            "{id}"
        );
    }
}
